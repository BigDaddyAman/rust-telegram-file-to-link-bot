use axum::{
    http::{
        StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER},
    },
    response::{Html, IntoResponse, Response},
};

pub async fn stylesheet() -> impl IntoResponse {
    (
        [
            (CONTENT_TYPE, "text/css; charset=utf-8"),
            (CACHE_CONTROL, "public, max-age=3600"),
        ],
        include_str!("../../static/css/status.css"),
    )
}

fn page(status: StatusCode, title: &str, message: &str, retry: bool) -> Response {
    let action = if retry {
        r#"<a href="">Retry download</a>"#
    } else {
        ""
    };
    let html = include_str!("../../templates/status.html")
        .replace("{{code}}", status.as_str())
        .replace("{{title}}", title)
        .replace("{{message}}", message)
        .replace("{{action}}", action);
    (status, [(CACHE_CONTROL, "private, no-store")], Html(html)).into_response()
}

pub fn expired() -> Response {
    page(
        StatusCode::GONE,
        "This link expired",
        "Need the file? Ask the sender to upload it again and send you a fresh link.",
        false,
    )
}

pub fn missing() -> Response {
    page(
        StatusCode::NOT_FOUND,
        "We couldn’t find that file",
        "Check that you copied the whole link. If it’s correct, the file may be gone or the link may have expired. Ask the sender for a new link.",
        false,
    )
}

pub fn limited(seconds: u64) -> Response {
    let unit = if seconds == 1 { "second" } else { "seconds" };
    let mut response = page(
        StatusCode::TOO_MANY_REQUESTS,
        "Give it a moment",
        &format!(
            "We’ve had a lot of download requests from your network. Wait {seconds} {unit}, then try again."
        ),
        true,
    );
    response.headers_mut().insert(RETRY_AFTER, seconds.into());
    response
}

pub fn disconnected() -> Response {
    page(
        StatusCode::SERVICE_UNAVAILABLE,
        "This file is offline",
        "The storage location for this file is disconnected. Ask the sender to upload it again and share a new link.",
        false,
    )
}

pub fn unavailable() -> Response {
    page(
        StatusCode::SERVICE_UNAVAILABLE,
        "We can’t get your file right now",
        "Give us a few minutes, then try downloading it again.",
        true,
    )
}

pub fn range_error() -> Response {
    page(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "We can’t pick up where you left off",
        "Your download can’t resume from that point. Start it again from the beginning.",
        true,
    )
}
