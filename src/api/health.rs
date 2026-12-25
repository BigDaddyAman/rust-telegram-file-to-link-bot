use crate::app::state::App;
use axum::{
    extract::State,
    http::{
        StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    response::IntoResponse,
};
use std::{sync::atomic::Ordering, time::Duration};
use tokio::time::{Instant, timeout};

fn status(code: StatusCode, body: &'static str) -> impl IntoResponse {
    (
        code,
        [
            (CONTENT_TYPE, "application/json"),
            (CACHE_CONTROL, "no-store"),
        ],
        body,
    )
}

pub async fn live() -> impl IntoResponse {
    status(StatusCode::OK, r#"{"status":"ok"}"#)
}

async fn dependencies(app: &App) -> bool {
    let mut cached = app.dependency_probe.lock().await;
    if let Some((checked, ok)) = *cached
        && checked.elapsed() < Duration::from_secs(3)
    {
        return ok;
    }
    let mut redis = app.redis.clone();
    let ping = redis::cmd("PING");
    let check = async {
        let (db, cache) = tokio::join!(
            sqlx::query("SELECT 1").execute(&app.db),
            ping.query_async::<String>(&mut redis)
        );
        db.is_ok() && cache.is_ok_and(|reply| reply == "PONG")
    };
    let ok = matches!(timeout(Duration::from_secs(2), check).await, Ok(true));
    *cached = Some((Instant::now(), ok));
    ok
}

pub async fn ready(State(app): State<App>) -> impl IntoResponse {
    let connected = || !app.queue.is_closed() && app.telegram_ready.load(Ordering::Acquire);
    if connected() && dependencies(&app).await && connected() {
        status(StatusCode::OK, r#"{"status":"ready"}"#)
    } else {
        status(StatusCode::SERVICE_UNAVAILABLE, r#"{"status":"not_ready"}"#)
    }
}
