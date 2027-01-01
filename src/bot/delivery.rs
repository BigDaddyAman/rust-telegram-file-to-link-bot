use super::utils::{access::is_allowed, format_size, mode::format_ttl};
use crate::app::state::App;
use anyhow::{Context, Result};
use grammers_client::{Client, InvocationError, message::InputMessage, session::types::PeerId};
use sqlx::Row;
use tokio::time::{Duration, sleep, timeout};
use tokio_util::sync::CancellationToken;

pub fn flood_wait(error: &InvocationError) -> Option<u64> {
    if let InvocationError::Rpc(rpc) = error
        && rpc.code == 420
    {
        return rpc.value.map(u64::from);
    }
    None
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

struct Link {
    id: String,
    user: i64,
    status: Option<i32>,
    attempts: i32,
    name: String,
    size: i64,
    ttl: Option<i64>,
}

impl Link {
    fn message(&self, url: &str) -> InputMessage {
        let expiration = match self.ttl {
            None => "♾️ <b>This link won’t expire.</b>".to_owned(),
            Some(ttl) => format!("⏳ <b>Expires in</b> {}", format_ttl(ttl)),
        };
        let size = format_size(self.size.max(0) as u64);
        let text = format!(
            "✅ <b>Your file is ready!</b>

📄 <b>{}</b>
📦 {size}
{expiration}

🔗 <b>Download link</b>
{}

<i>Anyone with the link can download this file.</i>",
            escape(&self.name),
            escape(url)
        );
        InputMessage::new().html(text).link_preview(false)
    }
}

async fn claim(app: &App) -> Result<Option<Link>> {
    let row = sqlx::query(
        "WITH due AS (
           SELECT p.file_id FROM pending_links p JOIN files f USING(file_id)
           WHERE p.bot_id=$1 AND p.next_attempt<=NOW() AND (p.attempts<8 OR p.retry_requested)
             AND f.storage_target=$2
             AND (f.expires_at IS NULL OR f.expires_at>NOW())
           ORDER BY p.next_attempt LIMIT 1 FOR UPDATE OF p SKIP LOCKED
         )
         UPDATE pending_links p SET next_attempt=NOW()+INTERVAL '45 seconds',
             attempts=CASE WHEN p.retry_requested THEN 1 ELSE p.attempts+1 END, retry_requested=FALSE
         FROM due JOIN files f ON f.file_id=due.file_id
         WHERE p.file_id=due.file_id
         RETURNING p.file_id,p.user_id,p.status_id,p.attempts,f.name,f.file_size,
           CEIL(EXTRACT(EPOCH FROM f.expires_at-NOW()))::bigint AS ttl"
    ).bind(app.config.bot_id).bind(&app.storage_target).fetch_optional(&app.db).await?;
    let Some(row) = row else { return Ok(None) };
    Ok(Some(Link {
        id: row.try_get("file_id")?,
        user: row.try_get("user_id")?,
        status: row.try_get("status_id")?,
        attempts: row.try_get("attempts")?,
        name: row.try_get("name")?,
        size: row.try_get("file_size")?,
        ttl: row.try_get("ttl")?,
    }))
}

async fn deliver(client: &Client, app: &App, link: &Link) -> Result<Option<u64>> {
    let peer = PeerId::user(link.user)
        .context("Invalid Telegram recipient")?
        .to_ambient_ref();
    let url = format!("{}/file/{}", app.config.base_url, link.id);
    let message = link.message(&url);
    if let Some(id) = link.status {
        match client.edit_message(peer, id, message.clone()).await {
            Ok(()) => return Ok(None),
            Err(InvocationError::Rpc(rpc)) if rpc.name == "MESSAGE_NOT_MODIFIED" => {
                return Ok(None);
            }
            Err(e) if flood_wait(&e).is_some() => return Ok(flood_wait(&e)),
            Err(InvocationError::Rpc(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let content = if link.attempts > 1 {
        InputMessage::new().text(url).link_preview(false)
    } else {
        message
    };
    match client.send_message(peer, content).await {
        Ok(_) => Ok(None),
        Err(e) if flood_wait(&e).is_some() => Ok(flood_wait(&e)),
        Err(e) => Err(e.into()),
    }
}

async fn send_next(client: &Client, app: &App) -> Result<bool> {
    let Some(link) = claim(app).await? else {
        return Ok(false);
    };
    if !is_allowed(&app.config, link.user) {
        sqlx::query("UPDATE pending_links SET attempts=8, next_attempt=NOW() WHERE file_id=$1")
            .bind(&link.id)
            .execute(&app.db)
            .await?;
        return Ok(true);
    }
    let delay = match timeout(Duration::from_secs(15), deliver(client, app, &link)).await {
        Ok(Ok(wait)) => wait,
        failure => {
            eprintln!(
                "Link delivery attempt {} failed: {failure:?}",
                link.attempts
            );
            Some(5_u64 << (link.attempts - 1))
        }
    };
    if let Some(seconds) = delay {
        sqlx::query(
            "UPDATE pending_links SET next_attempt=NOW()+$1::bigint * INTERVAL '1 second'
                     WHERE file_id=$2 AND attempts=$3",
        )
        .bind(i64::try_from(seconds.max(1))?)
        .bind(&link.id)
        .bind(link.attempts)
        .execute(&app.db)
        .await?;
    } else {
        sqlx::query("DELETE FROM pending_links WHERE file_id=$1 AND attempts=$2")
            .bind(&link.id)
            .bind(link.attempts)
            .execute(&app.db)
            .await?;
    }
    Ok(true)
}

pub async fn run(client: Client, app: App, drain: CancellationToken) {
    loop {
        let draining = drain.is_cancelled();
        match send_next(&client, &app).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => eprintln!("Pending link delivery failed: {e:#}"),
        }
        if draining {
            break;
        }
        tokio::select! {
            _ = drain.cancelled() => {}
            _ = app.links_ready.notified() => {}
            _ = sleep(Duration::from_secs(3)) => {}
        }
    }
}

pub async fn recover(app: &App, user: i64) -> Result<&'static str> {
    let count: i64 = sqlx::query_scalar(
        "WITH pending AS (
           UPDATE pending_links p SET retry_requested=TRUE
           FROM files f WHERE p.file_id=f.file_id AND p.bot_id=$1 AND p.user_id=$2
             AND f.storage_target=$3
             AND (f.expires_at IS NULL OR f.expires_at>NOW())
           RETURNING p.file_id
         ) SELECT COUNT(*) FROM pending",
    )
    .bind(app.config.bot_id)
    .bind(user)
    .bind(&app.storage_target)
    .fetch_one(&app.db)
    .await?;
    if count == 0 {
        return Ok("You have no undelivered links.");
    }
    app.links_ready.notify_one();
    Ok("I’ll retry your pending links as soon as Telegram allows.")
}
