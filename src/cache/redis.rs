use crate::app::state::App;
use anyhow::Result;
use redis::{
    Client,
    aio::{ConnectionManager, ConnectionManagerConfig},
};
use std::{net::IpAddr, time::Duration};

pub async fn connect(url: &str) -> Result<ConnectionManager> {
    let timeout = Some(Duration::from_secs(5));
    let options = ConnectionManagerConfig::new()
        .set_connection_timeout(timeout)
        .set_response_timeout(timeout);
    let mut conn = ConnectionManager::new_with_config(Client::open(url)?, options).await?;
    let _: String = redis::cmd("PING").query_async(&mut conn).await?;
    Ok(conn)
}

pub async fn retry_after(app: &App, ip: IpAddr) -> Result<Option<u64>> {
    if app.config.rate_limit == 0 {
        return Ok(None);
    }
    let key = format!("rate:global:{ip}");
    let (count, ttl): (u64, i64) = redis::pipe()
        .atomic()
        .cmd("INCR")
        .arg(&key)
        .cmd("EXPIRE")
        .arg(&key)
        .arg(app.config.window)
        .arg("NX")
        .ignore()
        .cmd("TTL")
        .arg(&key)
        .query_async(&mut app.redis.clone())
        .await?;
    Ok((count > app.config.rate_limit).then_some(ttl.max(1) as u64))
}

pub async fn remember_expired(conn: &ConnectionManager, id: &str) -> Result<()> {
    let _: () = redis::cmd("SET")
        .arg(format!("expired:{id}"))
        .arg(1)
        .arg("EX")
        .arg(86400)
        .query_async(&mut conn.clone())
        .await?;
    Ok(())
}

pub async fn was_expired(conn: &ConnectionManager, id: &str) -> Result<bool> {
    Ok(redis::cmd("EXISTS")
        .arg(format!("expired:{id}"))
        .query_async(&mut conn.clone())
        .await?)
}

pub async fn count_download(app: &App, ip: IpAddr, id: &str) -> Result<()> {
    let first: Option<String> = redis::cmd("SET")
        .arg(format!("downloaded:{ip}:{id}"))
        .arg(1)
        .arg("NX")
        .arg("EX")
        .arg(3600)
        .query_async(&mut app.redis.clone())
        .await?;
    if first.is_some() {
        sqlx::query(
            "UPDATE files SET downloads=downloads+1 WHERE file_id=$1 AND storage_target=$2",
        )
        .bind(id)
        .bind(&app.storage_target)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}
