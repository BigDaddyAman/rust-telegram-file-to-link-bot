use super::publish::{Recipient, Uncertain, store_and_publish};
use crate::{
    app::state::{App, TEMP_PREFIX},
    bot::{delivery::flood_wait, utils::mode::get_mode},
    config::MIB,
    db::database,
};
use anyhow::{Context, Result};
use grammers_client::{
    Client, InvocationError,
    media::Media,
    message::{InputMessage, Message},
    sender::{AutoSleep, RetryContext, RetryPolicy, RpcError},
    tl::{Identifiable, functions::upload::GetFile},
};
use std::{io::ErrorKind, ops::ControlFlow, path::Path, time::Duration};
use tokio::{
    fs::File,
    io::AsyncWriteExt,
    time::{sleep, timeout},
};
use uuid::Uuid;

const CHUNK_BYTES: i32 = 512 * 1024;
const PARALLEL_THRESHOLD: u64 = 10 * MIB;
const CHUNK_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 3;

pub(crate) struct DownloadRetry(AutoSleep);

impl Default for DownloadRetry {
    fn default() -> Self {
        Self(AutoSleep {
            threshold: Duration::from_secs(5),
            ..Default::default()
        })
    }
}

fn temporary_rpc(rpc: &RpcError) -> bool {
    matches!(rpc.code, -503 | 500..=599) || rpc.name.eq_ignore_ascii_case("TIMEOUT")
}

fn retry_in_sender(error: &InvocationError) -> bool {
    matches!(error, InvocationError::Rpc(rpc)
        if rpc.caused_by == Some(GetFile::CONSTRUCTOR_ID) && temporary_rpc(rpc))
}

impl RetryPolicy for DownloadRetry {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        let attempt = ctx.fail_count.get();
        if attempt <= MAX_RETRIES && retry_in_sender(&ctx.error) {
            let seconds = 1_u64 << (attempt - 1);
            eprintln!(
                "Telegram {}. Retrying chunk {attempt}/{MAX_RETRIES} in {seconds}s",
                ctx.error
            );
            return ControlFlow::Continue(Duration::from_secs(seconds));
        }
        self.0.should_retry(ctx)
    }
}

fn filename(media: &Media, id: &str) -> String {
    let Media::Document(document) = media else {
        return format!("{id}.jpg");
    };
    let name = document
        .name()
        .unwrap_or("")
        .replace(|c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c), "_");
    let name = name.trim();
    if name.trim_matches('.').is_empty() {
        format!("{id}.bin")
    } else {
        name.to_owned()
    }
}

async fn notify(msg: &Message, status: Option<&Message>, text: &str) {
    let content = InputMessage::new().html(text).link_preview(false);
    let duration = Duration::from_secs(4);
    if let Some(previous) = status {
        match timeout(duration, previous.edit(content.clone())).await {
            Ok(Ok(())) => return,
            Ok(Err(e)) if flood_wait(&e).is_some() => return,
            _ => {}
        }
    }
    let _ = timeout(duration, msg.reply(content)).await;
}

async fn progress(status: Option<&Message>, text: &str) {
    if let Some(status) = status {
        let _ = timeout(
            Duration::from_secs(4),
            status.edit(InputMessage::new().html(text)),
        )
        .await;
    }
}

pub async fn run(
    app: &App,
    client: &Client,
    msg: &Message,
    user: i64,
    media: &Media,
    permit: tokio::sync::SemaphorePermit<'_>,
) {
    let id = Uuid::new_v4().simple().to_string();
    match database::claim_upload(&app.db, app.config.bot_id, user, msg.id(), &id).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            eprintln!("Upload registration failed: {e:#}");
            notify(
                msg,
                None,
                "I couldn’t start the upload. Please send the file again in a moment.",
            )
            .await;
            return;
        }
    }
    let status = timeout(
        Duration::from_secs(4),
        msg.reply("📥 Got it! Your file is in the queue."),
    )
    .await
    .ok()
    .and_then(Result::ok);
    let status = status.as_ref();
    let result = match app.slots.acquire().await {
        Ok(_slot) => process(app, client, user, media, status, &id).await,
        Err(_) => Ok(Some(
            "The bot is restarting. Please send your file again in a moment.".into(),
        )),
    };
    drop(permit);
    if !matches!(&result, Ok(None))
        && let Err(e) = database::release_upload(&app.db, &id).await
    {
        eprintln!("Could not release upload registration: {e:#}");
    }
    match result {
        Ok(None) => app.links_ready.notify_one(),
        Ok(Some(text)) => notify(msg, status, &text).await,
        Err(e) => {
            eprintln!("Upload failed for message {}: {e:#}", msg.id());
            let text = if e.is::<Uncertain>() {
                "I couldn’t confirm the upload. Try /recover before sending the file again.".into()
            } else if let Some(wait) = e.downcast_ref::<InvocationError>().and_then(flood_wait) {
                let unit = if wait == 1 { "second" } else { "seconds" };
                format!("Telegram needs a moment. Try again in {wait} {unit}.")
            } else if e
                .downcast_ref::<InvocationError>()
                .is_some_and(transient_download_error)
            {
                "I couldn’t finish downloading your file from Telegram after several tries. Please send it again in a few minutes.".into()
            } else if e.downcast_ref::<std::io::Error>().is_some_and(|err| {
                matches!(
                    err.kind(),
                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded
                )
            }) {
                "I’m short on storage space. Try a smaller file or come back later.".into()
            } else {
                "I couldn’t finish the upload. Please send the file again.".into()
            };
            notify(msg, status, &text).await;
        }
    }
}

async fn process(
    app: &App,
    client: &Client,
    user: i64,
    media: &Media,
    status: Option<&Message>,
    id: &str,
) -> Result<Option<String>> {
    let Some(size) = media.size().filter(|s| *s > 0).map(|s| s as u64) else {
        return Ok(Some(
            "I couldn’t check the file size. Try sending it as a document.".into(),
        ));
    };
    let mb = size as f64 / MIB as f64;
    if let Some(max) = app.config.max_mb
        && size > max.saturating_mul(MIB)
    {
        return Ok(Some(format!(
            "📦 <b>This file is too big</b>

Your file is <b>{mb:.2} MB</b>. Send a file that’s <b>{max} MB</b> or smaller."
        )));
    }
    let ttl = get_mode(app, user).await?;
    progress(status, "📥 Downloading your file from Telegram…").await;
    let name = filename(media, id);
    let _space = app.reserve(size).await?;
    let root = app.config.uploads.clone();
    let directory = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new()
            .prefix(TEMP_PREFIX)
            .tempdir_in(root)
    })
    .await??;
    let path = directory.path().join("payload");
    if !download(client, media, &path, size, status).await? {
        return Ok(Some(
            "I only got part of your file from Telegram. Please send it again.".into(),
        ));
    }
    progress(status, "📤 Saving your file and getting your link ready…").await;
    let recipient = Recipient {
        user_id: user,
        status_id: status.map(Message::id),
    };
    store_and_publish(app, &path, recipient, id, &name, size, ttl).await?;
    Ok(None)
}

fn transient_download_error(error: &InvocationError) -> bool {
    match error {
        InvocationError::Rpc(rpc) => temporary_rpc(rpc),
        InvocationError::Io(e) => matches!(
            e.kind(),
            ErrorKind::TimedOut
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::ConnectionRefused
                | ErrorKind::BrokenPipe
                | ErrorKind::NotConnected
                | ErrorKind::Interrupted
                | ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

async fn download(
    client: &Client,
    media: &Media,
    dest: &Path,
    expected: u64,
    status: Option<&Message>,
) -> Result<bool> {
    if expected > PARALLEL_THRESHOLD {
        match client.download_media(media, dest).await {
            Ok(()) if tokio::fs::metadata(dest).await?.len() == expected => return Ok(true),
            Ok(()) => eprintln!("Parallel download size mismatch. Restarting sequentially."),
            Err(InvocationError::Io(e))
                if matches!(
                    e.kind(),
                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded | ErrorKind::PermissionDenied
                ) =>
            {
                return Err(e.into());
            }
            Err(error) => {
                if let Some(wait) = flood_wait(&error) {
                    if wait > 10 {
                        return Err(error.into());
                    }
                    sleep(Duration::from_secs(wait)).await;
                }
                eprintln!("Parallel download failed: {error}. Restarting sequentially.");
            }
        }
        progress(status, "📥 Retrying your file with a single download…").await;
    }
    download_sequential(client, media, dest, expected).await
}

async fn download_sequential(
    client: &Client,
    media: &Media,
    dest: &Path,
    expected: u64,
) -> Result<bool> {
    let mut output = File::create(dest).await?;
    let mut stream = client.iter_download(media).chunk_size(CHUNK_BYTES);
    let mut total = 0_u64;
    let mut retries = 0_u32;

    while total < expected {
        let wanted = (expected - total).min(CHUNK_BYTES as u64);
        let error = match timeout(CHUNK_TIMEOUT, stream.next()).await {
            Ok(Ok(Some(chunk))) if chunk.len() as u64 == wanted => {
                output.write_all(&chunk).await?;
                total += wanted;
                retries = 0;
                continue;
            }
            Ok(Ok(Some(chunk))) if chunk.len() as u64 > wanted => return Ok(false),
            Ok(Ok(_)) => InvocationError::Io(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "Telegram returned an incomplete chunk",
            )),
            Ok(Err(error)) => error,
            Err(_) => InvocationError::Io(std::io::Error::new(
                ErrorKind::TimedOut,
                "Telegram upload.getFile exceeded 30 seconds",
            )),
        };

        let wait = flood_wait(&error);
        if retries >= MAX_RETRIES
            || retry_in_sender(&error)
            || wait.is_some_and(|seconds| seconds > 10)
            || (wait.is_none() && !transient_download_error(&error))
        {
            return Err(error)
                .with_context(|| format!("Telegram download stopped at {total}/{expected} bytes"));
        }
        let seconds = wait.unwrap_or(1_u64 << retries);
        retries += 1;
        eprintln!(
            "Telegram download at {total}/{expected} bytes: {error}. Retry {retries}/{MAX_RETRIES} in {seconds}s"
        );
        sleep(Duration::from_secs(seconds)).await;
        let offset = i32::try_from(total / CHUNK_BYTES as u64)?;
        stream = client
            .iter_download(media)
            .chunk_size(CHUNK_BYTES)
            .skip_chunks(offset);
    }
    output.flush().await?;
    Ok(output.metadata().await?.len() == expected)
}
