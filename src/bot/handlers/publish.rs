use crate::app::state::App;
use anyhow::Result;
use std::path::Path;

#[derive(Debug)]
pub struct Uncertain;

impl std::fmt::Display for Uncertain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not confirm upload publication")
    }
}

impl std::error::Error for Uncertain {}

pub struct Recipient {
    pub user_id: i64,
    pub status_id: Option<i32>,
}

pub async fn store_and_publish(
    app: &App,
    temp: &Path,
    recipient: Recipient,
    id: &str,
    name: &str,
    size: u64,
    ttl: i64,
) -> Result<()> {
    let path = app
        .storage
        .new_path(&app.db, app.config.bot_id, recipient.user_id)
        .await?;
    let backend = app.config.backend();
    sqlx::query(
        "INSERT INTO pending_uploads (file_id,path,backend,storage_target) VALUES ($1,$2,$3,$4)",
    )
    .bind(id)
    .bind(&path)
    .bind(backend)
    .bind(&app.storage_target)
    .execute(&app.db)
    .await?;
    if let Err(e) = app.storage.store(temp, &path, size, app, id).await {
        if let Err(cleanup) = app.discard_pending(id).await {
            eprintln!("Failed to remove pending upload: {cleanup:#}");
        }
        return Err(e);
    }
    let publication = sqlx::query(
        "WITH ready AS (
            DELETE FROM pending_uploads WHERE file_id=$1 AND storage_target=$5
            RETURNING file_id,path,backend,storage_target
         ), published AS (
            INSERT INTO files (file_id,path,backend,storage_target,name,file_size,expires_at)
            SELECT file_id,path,backend,storage_target,$2,$3,
               NOW() + NULLIF($4::bigint,0) * INTERVAL '1 second'
            FROM ready RETURNING file_id
         )
         INSERT INTO pending_links (file_id,bot_id,user_id,status_id)
         SELECT file_id,$6,$7,$8 FROM published",
    )
    .bind(id)
    .bind(name)
    .bind(i64::try_from(size)?)
    .bind(ttl)
    .bind(&app.storage_target)
    .bind(app.config.bot_id)
    .bind(recipient.user_id)
    .bind(recipient.status_id)
    .execute(&app.db)
    .await;
    let error = match publication {
        Ok(result) if result.rows_affected() == 1 => return Ok(()),
        Ok(_) => anyhow::anyhow!("Upload record missing"),
        Err(e) => e.into(),
    };
    let reconcile = async {
        if app.discard_pending(id).await? {
            return Ok::<bool, anyhow::Error>(false);
        }
        Ok(sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM files WHERE file_id=$1 AND path=$2 AND storage_target=$3)",
        )
        .bind(id)
        .bind(&path)
        .bind(&app.storage_target)
        .fetch_one(&app.db)
        .await?)
    }
    .await;
    match reconcile {
        Ok(true) => Ok(()),
        Ok(false) => Err(error),
        Err(e) => {
            eprintln!("Publication failed: {error:#}. Reconciliation failed: {e:#}");
            Err(Uncertain.into())
        }
    }
}
