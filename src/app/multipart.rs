use crate::config::MIB;
use anyhow::{Context, Result, ensure};
use aws_sdk_s3::{
    Client,
    primitives::{ByteStream, Length},
    types::{CompletedMultipartUpload, CompletedPart},
};
use std::path::Path;

pub const THRESHOLD: u64 = 64 * MIB;
const PART_SIZE: u64 = 16 * MIB;

pub async fn abort(client: &Client, bucket: &str, key: &str, upload: &str) -> Result<()> {
    match client
        .abort_multipart_upload()
        .bucket(bucket)
        .key(key)
        .upload_id(upload)
        .send()
        .await
    {
        Ok(_) => Ok(()),
        Err(e)
            if e.as_service_error()
                .is_some_and(|err| err.is_no_such_upload()) =>
        {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

pub async fn upload(
    client: &Client,
    bucket: &str,
    key: &str,
    temp: &Path,
    size: u64,
    state: &super::state::State,
    id: &str,
) -> Result<()> {
    let count = size.div_ceil(PART_SIZE);
    ensure!(count <= 10_000, "Too many multipart upload parts");
    let created = client
        .create_multipart_upload()
        .bucket(bucket)
        .key(key)
        .send()
        .await?;
    let upload = created.upload_id().context("Missing multipart upload ID")?;
    let saved = sqlx::query(
        "UPDATE pending_uploads SET multipart_id=$1 WHERE file_id=$2 AND path=$3 AND storage_target=$4",
    )
    .bind(upload)
    .bind(id)
    .bind(key)
    .bind(&state.storage_target)
    .execute(&state.db)
    .await;
    if !matches!(&saved, Ok(row) if row.rows_affected() == 1) {
        if let Err(e) = abort(client, bucket, key, upload).await {
            eprintln!("Could not abort untracked multipart upload: {e:#}");
        }
        saved?;
        anyhow::bail!("Missing pending upload");
    }
    let mut parts = Vec::with_capacity(count as usize);
    for index in 0..count {
        let offset = index * PART_SIZE;
        let length = PART_SIZE.min(size - offset);
        let number = (index + 1) as i32;
        let body = ByteStream::read_from()
            .path(temp)
            .offset(offset)
            .length(Length::Exact(length))
            .build()
            .await?;
        let part = client
            .upload_part()
            .bucket(bucket)
            .key(key)
            .upload_id(upload)
            .part_number(number)
            .body(body)
            .send()
            .await?;
        parts.push(
            CompletedPart::builder()
                .part_number(number)
                .e_tag(part.e_tag().context("Missing multipart ETag")?)
                .build(),
        );
    }
    let completed = CompletedMultipartUpload::builder()
        .set_parts(Some(parts))
        .build();
    client
        .complete_multipart_upload()
        .bucket(bucket)
        .key(key)
        .upload_id(upload)
        .multipart_upload(completed)
        .send()
        .await?;
    Ok(())
}
