use super::{
    delivery,
    handlers::{start, upload},
    utils::{access::is_allowed, mode},
};
use crate::app::state::App;
use anyhow::{Result, bail};
use grammers_client::{
    Client, SenderPool,
    client::UpdateStream,
    media::Media,
    message::{InputMessage, Message},
    sender::{ConnectionParams, UpdatesConfiguration},
    session::{storages::MemorySession, types::PeerKind},
    update::Update,
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    task::JoinSet,
    time::{Instant, sleep, timeout},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

pub struct Bot {
    client: Client,
    username: String,
    updates: UpdateStream,
    runner: AbortOnDropHandle<()>,
    session: Arc<MemorySession>,
}

impl Bot {
    pub async fn connect(app: &App) -> Result<Self> {
        Self::retry_connect(app, Arc::new(MemorySession::default()), true).await
    }

    async fn retry_connect(app: &App, session: Arc<MemorySession>, initial: bool) -> Result<Self> {
        let mut delay = 1;
        loop {
            let error =
                match timeout(Duration::from_secs(45), Self::open(app, session.clone())).await {
                    Ok(Ok(bot)) => return Ok(bot),
                    Ok(Err(e)) => e,
                    Err(e) => e.into(),
                };
            let rpc = error.downcast_ref::<grammers_client::InvocationError>();
            if matches!(rpc, Some(grammers_client::InvocationError::Rpc(e)) if matches!(e.name.as_str(), "ACCESS_TOKEN_INVALID" | "ACCESS_TOKEN_EXPIRED" | "API_ID_INVALID" | "API_ID_PUBLISHED_FLOOD"))
                || (initial && delay >= 8)
            {
                return Err(error);
            }
            let wait = rpc.and_then(delivery::flood_wait).unwrap_or(0).max(delay);
            eprintln!("Telegram connection failed. Retrying in {wait}s: {error:#}");
            sleep(Duration::from_secs(wait)).await;
            delay = (delay * 2).min(60);
        }
    }

    async fn open(app: &App, session: Arc<MemorySession>) -> Result<Self> {
        let SenderPool {
            runner,
            updates,
            handle,
        } = SenderPool::with_configuration(
            session.clone(),
            app.config.api_id,
            ConnectionParams {
                retry_policy: Box::new(upload::DownloadRetry::default()),
                ..Default::default()
            },
        );
        let client = Client::new(handle);
        let runner = AbortOnDropHandle::new(tokio::spawn(runner.run()));
        let authorized = client.is_authorized().await?;
        let me = if authorized {
            client.get_me().await?
        } else {
            client
                .bot_sign_in(&app.config.bot_token, &app.config.api_hash)
                .await?
        };
        if me.id().bare_id() != Some(app.config.bot_id) {
            bail!("Telegram bot identity mismatch");
        }
        let username = me.username().unwrap_or("").to_owned();
        let updates = client
            .stream_updates(
                updates,
                UpdatesConfiguration {
                    catch_up: authorized,
                },
            )
            .await
            .map_err(anyhow::Error::from_boxed)?;
        println!("Telegram @{username} ready with /start, /mode, /recover and uploads");
        Ok(Self {
            client,
            username,
            updates,
            runner,
            session,
        })
    }

    pub async fn run(mut self, app: App, stop: CancellationToken) -> Result<()> {
        let mut tasks = JoinSet::new();
        let mut delay = 1;
        loop {
            let started = Instant::now();
            let session = self.session.clone();
            let drain = CancellationToken::new();
            let mut worker = AbortOnDropHandle::new(tokio::spawn(delivery::run(
                self.client.clone(),
                app.clone(),
                drain.clone(),
            )));
            let heartbeat = self.client.clone();
            app.telegram_ready.store(true, Ordering::Release);
            let disconnected = tokio::select! {
                result = self.listen(&app, &stop, &mut tasks) => result,
                result = monitor_session(heartbeat, &app) => result,
                exit = &mut worker => Err(anyhow::anyhow!("Telegram delivery worker stopped: {exit:?}")),
            };
            app.telegram_ready.store(false, Ordering::Release);
            if stop.is_cancelled() {
                while tasks.join_next().await.is_some() {}
                drain.cancel();
                if !worker.is_finished() {
                    worker.await?;
                }
                return Ok(());
            }
            drop(worker);
            let _ = timeout(Duration::from_secs(3), self.updates.sync_update_state()).await;
            drop(self);
            if started.elapsed() >= Duration::from_secs(60) {
                delay = 1;
            }
            let wait = disconnected
                .err()
                .map(|error| {
                    eprintln!("Telegram updates stopped: {error:#}");
                    error
                        .downcast_ref::<grammers_client::InvocationError>()
                        .and_then(delivery::flood_wait)
                        .unwrap_or(0)
                })
                .unwrap_or(0)
                .max(delay);
            delay = (delay * 2).min(60);
            self = tokio::select! {
                _ = stop.cancelled() => {
                    while tasks.join_next().await.is_some() {}
                    return Ok(());
                }
                bot = async {
                    sleep(Duration::from_secs(wait)).await;
                    Self::retry_connect(&app, session, false).await
                } => bot?,
            };
        }
    }

    async fn listen(
        &mut self,
        app: &App,
        stop: &CancellationToken,
        tasks: &mut JoinSet<()>,
    ) -> Result<()> {
        let handler_limit = app.config.capacity + 16;
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => return Ok(()),
                Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Err(e) = result {
                        eprintln!("Telegram task failed: {e}");
                    }
                }
                _ = &mut self.runner => bail!("Telegram connection stopped"),
                result = self.updates.next(), if tasks.len() < handler_limit => {
                    if let Update::NewMessage(update) = result? {
                        let message = update.into_inner();
                        if message.outgoing() || !matches!(message.peer_id().kind(), PeerKind::User) {
                            continue;
                        }
                        let Some(user) = message.peer_id().bare_id() else { continue };
                        let app = Arc::clone(app);
                        let client = self.client.clone();
                        let username = self.username.clone();
                        tasks.spawn(async move {
                            if let Err(e) = dispatch(app, client, message, user, &username).await {
                                eprintln!("Telegram handler failed: {e:#}");
                            }
                        });
                    }
                }
            }
        }
    }
}

async fn monitor_session(client: Client, app: &App) -> Result<()> {
    let mut retry = false;
    loop {
        sleep(Duration::from_secs(if retry { 5 } else { 60 })).await;
        match timeout(Duration::from_secs(12), client.is_authorized()).await {
            Ok(Ok(true)) => {
                retry = false;
                app.telegram_ready.store(true, Ordering::Release);
            }
            Ok(Ok(false)) => bail!("Telegram session expired"),
            Ok(Err(e)) if delivery::flood_wait(&e).is_some() => {
                sleep(Duration::from_secs(delivery::flood_wait(&e).unwrap_or(60))).await;
            }
            _ if !retry => {
                retry = true;
                app.telegram_ready.store(false, Ordering::Release);
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => bail!("Telegram session check timed out"),
        }
    }
}

async fn dispatch(app: App, client: Client, msg: Message, user: i64, username: &str) -> Result<()> {
    let allowed = is_allowed(&app.config, user);
    if let Some(media @ (Media::Document(_) | Media::Photo(_))) = msg.media() {
        if !allowed {
            msg.reply("🔒 This bot is private. Ask the owner for access.")
                .await?;
        } else if let Ok(permit) = app.queue.try_acquire() {
            upload::run(&app, &client, &msg, user, &media, permit).await;
        } else if app.queue.is_closed() {
            msg.reply("The bot is restarting. Please send your file again in a moment.")
                .await?;
        } else {
            msg.reply("The upload queue is full. Send your file again in a bit.")
                .await?;
        }
        return Ok(());
    }
    let Some(mut cmd) = msg.text().split_whitespace().next() else {
        return Ok(());
    };
    if let Some((name, target)) = cmd.split_once('@') {
        if !target.eq_ignore_ascii_case(username) {
            return Ok(());
        }
        cmd = name;
    }
    let reply = match cmd.to_ascii_lowercase().as_str() {
        "/start" => start::welcome(allowed).to_owned(),
        "/mode" | "/recover" if !allowed => {
            "🔒 This bot is private. Ask the owner for access.".into()
        }
        "/recover" => delivery::recover(&app, user).await?.into(),
        "/mode" => mode::command(&app, user, msg.text()).await?,
        _ => return Ok(()),
    };
    msg.reply(InputMessage::new().html(reply)).await?;
    Ok(())
}
