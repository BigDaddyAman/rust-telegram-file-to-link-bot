use crate::config::Config;
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

pub async fn claim_upload(
    pool: &PgPool,
    bot: i64,
    user: i64,
    message: i32,
    id: &str,
) -> Result<bool> {
    let key = Sha256::new()
        .chain_update(bot.to_be_bytes())
        .chain_update(user.to_be_bytes())
        .chain_update(message.to_be_bytes())
        .finalize();
    let result = sqlx::query(
        "INSERT INTO upload_receipts (message_key,file_id) VALUES ($1,$2)
         ON CONFLICT (message_key) DO NOTHING",
    )
    .bind(key.to_vec())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn release_upload(pool: &PgPool, id: &str) -> Result<()> {
    sqlx::query(
        "DELETE FROM upload_receipts WHERE file_id=$1
         AND NOT EXISTS (SELECT FROM files WHERE file_id=$1)
         AND NOT EXISTS (SELECT FROM pending_uploads WHERE file_id=$1)",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn connect(config: &Config) -> Result<PgPool> {
    let options = config
        .database_url
        .parse::<PgConnectOptions>()?
        .options([("timezone", "UTC"), ("statement_timeout", "60000")]);
    let pool = PgPoolOptions::new()
        .min_connections(1)
        .max_connections(10)
        .connect_with(options)
        .await?;
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *tx)
        .await?;
    let target = match &config.bucket {
        None => config.uploads.to_string_lossy().into_owned(),
        Some(bucket) => format!(
            "{}|{bucket}",
            config
                .endpoint
                .as_deref()
                .unwrap_or("")
                .trim_end_matches('/')
        ),
    };
    let digest: String = Sha256::digest(target.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let identity = format!("{}:{digest}", config.backend());
    sqlx::query(
        "INSERT INTO settings (key,value) VALUES ('storage_target',$1) ON CONFLICT DO NOTHING",
    )
    .bind(&identity)
    .execute(&mut *tx)
    .await?;
    let previous: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key='storage_target' FOR UPDATE")
            .fetch_one(&mut *tx)
            .await?;
    let mismatch: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM files WHERE backend <> $1)
        OR EXISTS(SELECT FROM pending_uploads WHERE backend <> $1)",
    )
    .bind(config.backend())
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        !mismatch,
        "Existing uploads use a different STORAGE_BACKEND. Restore it before startup."
    );
    if previous != identity {
        let occupied: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM files) OR EXISTS(SELECT FROM pending_uploads)",
        )
        .fetch_one(&mut *tx)
        .await?;
        ensure!(
            !occupied,
            "Storage location changed. Restore the original volume path or S3 bucket."
        );
        sqlx::query("UPDATE settings SET value=$1 WHERE key='storage_target'")
            .bind(identity)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(pool)
}

pub async fn setting(pool: &PgPool, key: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM settings WHERE key=$1")
            .bind(key)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn set_setting(pool: &PgPool, key: &str, value: String) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key,value) VALUES ($1,$2)
        ON CONFLICT (key) DO UPDATE SET value=EXCLUDED.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}
