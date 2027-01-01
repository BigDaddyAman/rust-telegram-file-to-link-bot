use super::{health, pages, presigned};
use crate::{
    app::{
        client_ip::client_ip,
        state::App,
        storage::{Storage, can_presign},
    },
    cache::redis::{count_download, retry_after, was_expired},
};
use anyhow::Result;
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Path, Request, State},
    http::{HeaderMap, Method, StatusCode, header::*},
    response::Response,
    routing::get,
};
use futures_util::TryStreamExt;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::{
    net::{IpAddr, SocketAddr},
    time::SystemTime,
};
use tokio_util::io::ReaderStream;
use tower_http::services::ServeFile;

pub fn router(app: App) -> Router {
    Router::new()
        .route("/health", get(health::live))
        .route("/ready", get(health::ready))
        .route("/file/{file_id}", get(get_file))
        .route("/static/css/status.css", get(pages::stylesheet))
        .layer(axum::middleware::map_response(security_headers))
        .with_state(app)
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
    );
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
    );
    response
}

async fn get_file(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let ip = client_ip(peer.ip(), request.headers(), &app.config);
    match download(app, ip, id, request).await {
        Ok(response) => response,
        Err(e) => {
            eprintln!("Download unavailable: {e:#}");
            pages::unavailable()
        }
    }
}

async fn download(app: App, ip: IpAddr, id: String, request: Request) -> Result<Response> {
    if let Some(seconds) = retry_after(&app, ip).await? {
        return Ok(pages::limited(seconds));
    }
    let started = SystemTime::now();
    let row = sqlx::query_as::<_, (String, String, bool, Option<i64>, bool)>(
        "SELECT path,name,COALESCE(expires_at <= NOW(), FALSE),
                FLOOR(EXTRACT(EPOCH FROM expires_at - NOW()))::bigint,
                storage_target IS NOT DISTINCT FROM $2
         FROM files WHERE file_id=$1",
    )
    .bind(&id)
    .bind(&app.storage_target)
    .fetch_optional(&app.db)
    .await?;
    let Some((path, name, expired, remaining_seconds, active)) = row else {
        if was_expired(&app.redis, &id).await.unwrap_or(false) {
            return Ok(pages::expired());
        }
        return Ok(pages::missing());
    };
    if expired {
        return Ok(pages::expired());
    }
    if !active {
        return Ok(pages::disconnected());
    }
    app.storage.validate(&path)?;
    let filename = utf8_percent_encode(&name, NON_ALPHANUMERIC);
    let disposition = format!("attachment; filename*=UTF-8''{filename}");
    let mut response = match &app.storage {
        Storage::Local(_) => {
            match tokio::fs::symlink_metadata(&path).await {
                Ok(info) if info.is_file() => {}
                Ok(_) => return Ok(pages::missing()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(pages::missing()),
                Err(e) => return Err(e.into()),
            }
            let res = ServeFile::new(&path)
                .with_buf_chunk_size(262144)
                .try_call(request)
                .await?;
            if res.status() == StatusCode::NOT_FOUND {
                return Ok(pages::missing());
            }
            if res.status() == StatusCode::RANGE_NOT_SATISFIABLE {
                let mut page = pages::range_error();
                if let Some(range) = res.headers().get(CONTENT_RANGE) {
                    page.headers_mut().insert(CONTENT_RANGE, range.clone());
                }
                return Ok(page);
            }
            res.map(Body::new)
        }
        Storage::S3 { client, bucket } => {
            if app.config.presign_downloads && can_presign(&path) {
                let head = request.method() == Method::HEAD;
                let response = presigned::download(
                    client,
                    bucket,
                    &path,
                    &disposition,
                    started,
                    remaining_seconds,
                    head,
                )
                .await?;
                if response.status() == StatusCode::TEMPORARY_REDIRECT {
                    record_download(app.clone(), ip, id);
                }
                return Ok(response);
            }
            let mut get = client.get_object().bucket(bucket).key(&path);
            if let Some(range) = single_range(request.headers()) {
                get = get.range(range);
            }
            let object = match get.send().await {
                Ok(obj) => obj,
                Err(e) => match e.raw_response().map(|r| r.status().as_u16()) {
                    Some(404) => return Ok(pages::missing()),
                    Some(416) => return Ok(pages::range_error()),
                    _ => return Err(e.into()),
                },
            };
            let mut res = Response::builder().header(ACCEPT_RANGES, "bytes");
            if let Some(length) = object.content_length() {
                res = res.header(CONTENT_LENGTH, length.to_string());
            }
            if let Some(range) = object.content_range() {
                res = res
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(CONTENT_RANGE, range);
            }
            let stream = ReaderStream::with_capacity(object.body.into_async_read(), 262144);
            res.body(Body::from_stream(stream))?
        }
    };
    if !response.status().is_success() {
        return Ok(response);
    }
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, "private, no-store".parse()?);
    headers.insert(CONTENT_TYPE, "application/octet-stream".parse()?);
    headers.insert(CONTENT_DISPOSITION, disposition.parse()?);
    let mut remaining = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    Ok(response.map(move |body| {
        let stream = body.into_data_stream().inspect_ok(move |chunk| {
            if let Some(left) = remaining {
                remaining = left.checked_sub(chunk.len());
                if remaining == Some(0) {
                    remaining = None;
                    record_download(app.clone(), ip, id.clone());
                }
            }
        });
        Body::from_stream(stream)
    }))
}

fn record_download(app: App, ip: IpAddr, id: String) {
    tokio::spawn(async move {
        if let Err(e) = count_download(&app, ip, &id).await {
            eprintln!("Download statistics unavailable: {e:#}");
        }
    });
}

fn single_range(headers: &HeaderMap) -> Option<&str> {
    if headers.contains_key(IF_RANGE) {
        return None;
    }
    let range = headers.get(RANGE)?.to_str().ok()?;
    let (start, end) = range.strip_prefix("bytes=")?.split_once('-')?;
    ((!start.is_empty() || !end.is_empty())
        && start.bytes().chain(end.bytes()).all(|b| b.is_ascii_digit()))
    .then_some(range)
}

#[tokio::test]
async fn protects_status_pages_and_preserves_download_headers() {
    let page = security_headers(pages::expired()).await;
    assert_eq!(page.status(), StatusCode::GONE);
    let headers = page.headers();
    assert_eq!(headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[X_FRAME_OPTIONS], "DENY");
    assert_eq!(headers[REFERRER_POLICY], "no-referrer");
    assert!(headers.contains_key("permissions-policy"));
    let policy = headers[CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.contains("style-src 'self'"));
    assert!(policy.contains("frame-ancestors 'none'"));

    let download = Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(CONTENT_RANGE, "bytes 0-2/6")
        .header(CONTENT_DISPOSITION, "attachment")
        .body(Body::from("abc"))
        .unwrap();
    let result = security_headers(download).await;
    assert_eq!(result.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(result.headers()[CONTENT_RANGE], "bytes 0-2/6");
    assert_eq!(result.headers()[CONTENT_DISPOSITION], "attachment");
    assert_eq!(
        axum::body::to_bytes(result.into_body(), 3).await.unwrap(),
        "abc"
    );
}
