use super::multipart;
use crate::config::Config;
use anyhow::{Result, ensure};
use aws_sdk_s3::{
    Client,
    config::{Region, RequestChecksumCalculation},
    primitives::ByteStream,
};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tokio::fs;
use uuid::Uuid;

fn random_key(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn can_presign(path: &str) -> bool {
    match path.split_once('/') {
        Some((folder, key)) => folder.strip_prefix("u-").is_some_and(random_key) && random_key(key),
        None => random_key(path),
    }
}

pub enum Storage {
    Local(PathBuf),
    S3 { client: Client, bucket: String },
}

impl Storage {
    pub async fn new(config: &Config) -> Self {
        let Some(bucket) = &config.bucket else {
            return Self::Local(config.uploads.clone());
        };
        let shared = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .region(Region::new(config.region.clone()))
            .load()
            .await;
        let mut builder =
            aws_sdk_s3::config::Builder::from(&shared).force_path_style(config.force_path_style);
        if let Some(endpoint) = &config.endpoint {
            builder = builder
                .endpoint_url(endpoint)
                .request_checksum_calculation(RequestChecksumCalculation::WhenRequired);
        }
        Self::S3 {
            client: Client::from_conf(builder.build()),
            bucket: bucket.clone(),
        }
    }

    pub async fn new_path(&self, db: &sqlx::PgPool, bot_id: i64, user_id: i64) -> Result<String> {
        let key = Uuid::new_v4().simple().to_string();
        match self {
            Self::Local(dir) => Ok(dir.join(key).to_string_lossy().into_owned()),
            Self::S3 { .. } => {
                let setting = format!("s3_folder:{bot_id}:{user_id}");
                let folder = match crate::db::database::setting(db, &setting).await? {
                    Some(value) => value,
                    None => {
                        sqlx::query_scalar::<_, String>(
                            "INSERT INTO settings (key,value) VALUES ($1,$2)
                         ON CONFLICT (key) DO UPDATE SET value=settings.value RETURNING value",
                        )
                        .bind(setting)
                        .bind(Uuid::new_v4().simple().to_string())
                        .fetch_one(db)
                        .await?
                    }
                };
                ensure!(random_key(&folder), "Invalid S3 folder identifier");
                Ok(format!("u-{folder}/{key}"))
            }
        }
    }

    pub fn validate(&self, path: &str) -> Result<()> {
        match self {
            Self::Local(dir) => ensure!(
                Path::new(path).parent() == Some(dir.as_path()),
                "Unexpected local storage path"
            ),
            Self::S3 { .. } => {
                let valid = match path.split_once('/') {
                    Some((user, key)) => {
                        can_presign(path)
                            || (user.bytes().all(|b| b.is_ascii_digit())
                                && user.parse::<i64>().is_ok_and(|id| id > 0)
                                && random_key(key))
                    }
                    None => !path.contains('\\') && !matches!(path, "" | "." | ".."),
                };
                ensure!(valid, "Unexpected bucket key");
            }
        }
        Ok(())
    }

    pub async fn store(
        &self,
        temp: &Path,
        path: &str,
        size: u64,
        state: &super::state::State,
        id: &str,
    ) -> Result<()> {
        self.validate(path)?;
        match self {
            Self::Local(_) => fs::rename(temp, path).await?,
            Self::S3 { client, bucket } if size >= multipart::THRESHOLD => {
                multipart::upload(client, bucket, path, temp, size, state, id).await?;
            }
            Self::S3 { client, bucket } => {
                client
                    .put_object()
                    .bucket(bucket)
                    .key(path)
                    .body(ByteStream::from_path(temp).await?)
                    .send()
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn abort(&self, path: &str, upload: &str) -> Result<()> {
        self.validate(path)?;
        if let Self::S3 { client, bucket } = self {
            multipart::abort(client, bucket, path, upload).await?;
        }
        Ok(())
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        self.validate(path)?;
        match self {
            Self::Local(_) => match fs::remove_file(path).await {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                result => result?,
            },
            Self::S3 { client, bucket } => {
                client
                    .delete_object()
                    .bucket(bucket)
                    .key(path)
                    .send()
                    .await?;
            }
        }
        Ok(())
    }
}
