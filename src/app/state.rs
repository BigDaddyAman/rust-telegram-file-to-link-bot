use super::{queue::UploadQueue, storage::Storage};
use crate::{cache, config::Config, db::database};
use anyhow::{Context, Result};
use redis::aio::ConnectionManager;
use sqlx::PgPool;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{fs, time};
use tokio_util::sync::CancellationToken;

pub type App = Arc<State>;
pub const TEMP_PREFIX: &str = ".filelink-";

pub struct State {
    pub config: Config,
    pub db: PgPool,
    pub redis: ConnectionManager,
    pub storage: Storage,
    pub storage_target: String,
    pub queue: UploadQueue,
    pub links_ready: tokio::sync::Notify,
    pub telegram_ready: AtomicBool,
    pub dependency_probe: tokio::sync::Mutex<Option<(time::Instant, bool)>>,
    reserved: AtomicU64,
}

pub struct Reservation<'a>(&'a AtomicU64, u64);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::SeqCst);
    }
}

impl State {
    pub async fn new(config: Config) -> Result<App> {
        let redis = cache::redis::connect(&config.redis_url)
            .await
            .context("Redis startup")?;
        let (db, storage_target) = database::connect(&config)
            .await
            .context("PostgreSQL startup")?;
        Ok(Arc::new(Self {
            redis,
            db,
            storage_target,
            storage: Storage::new(&config).await,
            queue: UploadQueue::new(&config),
            links_ready: tokio::sync::Notify::new(),
            telegram_ready: AtomicBool::new(false),
            dependency_probe: tokio::sync::Mutex::new(None),
            reserved: AtomicU64::new(0),
            config,
        }))
    }

    pub async fn reserve(&self, size: u64) -> Result<Reservation<'_>> {
        let dir = self.config.uploads.clone();
        let free = tokio::task::spawn_blocking(move || fs2::available_space(dir)).await??;
        let available = free.saturating_sub(self.config.reserve);
        self.reserved
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                used.checked_add(size).filter(|n| *n <= available)
            })
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::StorageFull))?;
        Ok(Reservation(&self.reserved, size))
    }

    pub async fn discard_pending(&self, id: &str) -> Result<bool> {
        let mut tx = self.db.begin().await?;
        let pending: Option<(String, Option<String>)> = sqlx::query_as(
            "DELETE FROM pending_uploads WHERE file_id=$1 AND storage_target=$2 RETURNING path,multipart_id",
        )
        .bind(id)
        .bind(&self.storage_target)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((path, upload)) = &pending {
            if let Some(upload) = upload {
                self.storage.abort(path, upload).await?;
            }
            self.storage.remove(path).await?;
        }
        tx.commit().await?;
        Ok(pending.is_some())
    }

    async fn purge(&self, id: &str, path: &str) -> Result<()> {
        self.storage.remove(path).await?;
        if let Err(e) = cache::redis::remember_expired(&self.redis, id).await {
            eprintln!("Could not cache link expiration: {e:#}");
        }
        sqlx::query("DELETE FROM files WHERE file_id=$1 AND path=$2 AND storage_target=$3 AND expires_at <= NOW()")
            .bind(id)
            .bind(path)
            .bind(&self.storage_target)
            .execute(&self.db)
            .await?;
        let cleared: redis::RedisResult<u64> = redis::cmd("DEL")
            .arg(format!("file:{id}"))
            .query_async(&mut self.redis.clone())
            .await;
        if let Err(e) = cleared {
            eprintln!("Could not clear legacy file cache: {e}");
        }
        Ok(())
    }

    async fn cleanup_once(&self) -> Result<()> {
        let enabled = database::setting(&self.db, "cleanup_enabled")
            .await?
            .is_none_or(|value| value == "true");
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT file_id,path FROM files WHERE expires_at <= NOW() AND ($1 OR delete_pending) AND storage_target=$2",
        )
        .bind(enabled)
        .bind(&self.storage_target)
        .fetch_all(&self.db)
        .await?;
        for (id, path) in rows {
            if let Err(e) = self.purge(&id, &path).await {
                eprintln!("Expired file cleanup failed: {e:#}");
            }
        }
        Ok(())
    }

    async fn recover(&self) -> Result<()> {
        let mut entries = fs::read_dir(&self.config.uploads).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX)
                && let Err(e) = clean_temp(&entry.path()).await
            {
                eprintln!("Temporary directory cleanup failed: {e:#}");
            }
        }
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT file_id FROM pending_uploads WHERE storage_target=$1 AND started_at < NOW() - INTERVAL '1 day'"
        ).bind(&self.storage_target).fetch_all(&self.db).await?;
        for id in ids {
            if let Err(e) = self.discard_pending(&id).await {
                eprintln!("Interrupted upload cleanup failed: {e:#}");
            }
        }
        sqlx::query(
            "DELETE FROM upload_receipts r WHERE received_at < NOW() - INTERVAL '1 day'
             AND NOT EXISTS (SELECT FROM files f WHERE f.file_id=r.file_id)
             AND NOT EXISTS (SELECT FROM pending_uploads p WHERE p.file_id=r.file_id)",
        )
        .execute(&self.db)
        .await?;
        Ok(())
    }

    pub async fn cleanup(self: Arc<Self>, stop: CancellationToken) {
        let mut expired = time::interval(Duration::from_secs(30));
        let mut recovery = time::interval(Duration::from_secs(3600));
        loop {
            let result = tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                _ = expired.tick() => self.cleanup_once().await,
                _ = recovery.tick() => self.recover().await,
            };
            if let Err(e) = result {
                eprintln!("Cleanup failed: {e:#}");
            }
        }
    }
}

async fn clean_temp(dir: &Path) -> Result<()> {
    let day = Duration::from_secs(86400);
    let info = fs::symlink_metadata(dir).await?;
    if !info.is_dir() || info.modified()?.elapsed()? < day {
        return Ok(());
    }
    let mut files = fs::read_dir(dir).await?;
    let mut paths = Vec::new();
    while let Some(file) = files.next_entry().await? {
        let info = file.metadata().await?;
        if !matches!(file.file_name().to_str(), Some("payload" | "payload.temp"))
            || !info.is_file()
            || info.modified()?.elapsed()? < day
        {
            return Ok(());
        }
        paths.push(file.path());
    }
    for path in paths {
        fs::remove_file(path).await?;
    }
    fs::remove_dir(dir).await?;
    Ok(())
}
