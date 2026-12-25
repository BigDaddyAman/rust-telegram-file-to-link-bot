use super::pages;
use anyhow::Result;
use aws_sdk_s3::{Client, presigning::PresigningConfig};
use axum::{
    body::Body,
    http::{
        StatusCode,
        header::{
            ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE,
            LOCATION, REFERRER_POLICY,
        },
    },
    response::Response,
};
use std::time::{Duration, SystemTime};

const MAX_SECONDS: i64 = 300;

pub async fn download(
    client: &Client,
    bucket: &str,
    key: &str,
    disposition: &str,
    started: SystemTime,
    remaining: Option<i64>,
    head: bool,
) -> Result<Response> {
    let seconds = remaining.unwrap_or(MAX_SECONDS).min(MAX_SECONDS);
    if seconds <= 0 {
        return Ok(pages::expired());
    }
    let metadata = match client.head_object().bucket(bucket).key(key).send().await {
        Ok(metadata) => metadata,
        Err(e) if e.raw_response().is_some_and(|r| r.status().as_u16() == 404) => {
            return Ok(pages::missing());
        }
        Err(e) => return Err(e.into()),
    };
    let response = Response::builder()
        .header(CACHE_CONTROL, "private, no-store")
        .header(REFERRER_POLICY, "no-referrer");
    if head {
        let mut response = response
            .header(ACCEPT_RANGES, "bytes")
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_DISPOSITION, disposition);
        if let Some(size) = metadata.content_length() {
            response = response.header(CONTENT_LENGTH, size.to_string());
        }
        return Ok(response.body(Body::empty())?);
    }
    let lifetime = Duration::from_secs(seconds as u64);
    let config = PresigningConfig::builder()
        .start_time(started)
        .expires_in(lifetime)
        .build()?;
    let signed = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .response_content_disposition(disposition)
        .response_content_type("application/octet-stream")
        .response_cache_control("private, no-store")
        .presigned(config)
        .await
        .map_err(|_| anyhow::anyhow!("Could not sign S3 download"))?;
    if SystemTime::now() >= started + lifetime {
        return Ok(pages::expired());
    }
    Ok(response
        .status(StatusCode::TEMPORARY_REDIRECT)
        .header(LOCATION, signed.uri())
        .body(Body::empty())?)
}
