//! What every module's handlers stand on: the API's error answer
//! (`{"error": message}` with a status) and the JSON body extractor whose
//! rejections are 400s in that shape. It knows no module; the modules use
//! it, and the shell (`server`) puts them together.

use crate::platform::log::{self, Reason, Told, Why};
use axum::extract::rejection::{BytesRejection, JsonRejection};
use axum::extract::{DefaultBodyLimit, Extension, FromRequest};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;

/// An error answered as `{"error": message}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        ApiError { status, message: message.into() }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("{what} not found"))
    }
    /// Logs what the log may show of the detail and answers a 500 without it.
    pub fn internal(context: &'static str, err: impl Reason) -> Self {
        log::error("request.failed", "a request could not be answered").word("doing", context).reason(err).write();
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{context} failed"))
    }
}

/// For the log of who goes on without what was asked; the cause of a 500
/// is in the `request.failed` line before it.
impl Reason for ApiError {
    fn why(&self) -> Why {
        Told::ours("it would be answered with HTTP {}", &[&self.status.as_u16()]).why()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        Self::internal("database query", e)
    }
}

/// `Json` whose rejections (bad JSON, missing fields, wrong content type,
/// a body too large) are answered in the API's error shape, in plain words.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        let max = req.extensions().get::<BodyLimit>().map_or(AXUMS_LIMIT, |l| l.0);
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(e) => Err(json_rejection(&e, max)),
        }
    }
}

/// The start of every sentence about a body that could not be read.
const NOT_THE_JSON: &str = "The request body is not the JSON this route expects";

/// The innermost cause's own words, trimmed to 160 characters.
fn innermost(e: &dyn std::error::Error) -> String {
    let mut cause = e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    let words = cause.to_string();
    if words.chars().count() > 160 {
        words.chars().take(159).collect::<String>() + "…"
    } else {
        words
    }
}

fn wrong_shape(serde_says: &str) -> ApiError {
    ApiError::bad_request(format!("{NOT_THE_JSON}: a field is missing or has the wrong type ({serde_says})."))
}

fn not_json() -> ApiError {
    ApiError::bad_request(format!("{NOT_THE_JSON}: it is not valid JSON."))
}

/// The largest body a module's routes take, for the sentence that says so.
#[derive(Clone, Copy)]
struct BodyLimit(usize);

/// What axum takes where no limit is set.
const AXUMS_LIMIT: usize = 2 * 1_048_576;

/// The routes, taking bodies of up to `max` bytes.
pub fn with_body_limit<S: Clone + Send + Sync + 'static>(routes: Router<S>, max: usize) -> Router<S> {
    routes.layer(DefaultBodyLimit::max(max)).layer(Extension(BodyLimit(max)))
}

/// A body over the limit: 413, with the limit in whole MB or KB. Where a
/// diff fits, it is the largest one a review takes, and some room.
fn too_large(max: usize) -> ApiError {
    let size = if max >= 1_048_576 { format!("{} MB", max / 1_048_576) } else { format!("{} KB", max / 1024) };
    let hint = if max >= crate::tools::fetch_diff::MAX_DIFF_BYTES { " Review a smaller change." } else { "" };
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, format!("The request is too large (over {size}).{hint}"))
}

fn json_rejection(e: &JsonRejection, max: usize) -> ApiError {
    match e {
        JsonRejection::JsonDataError(d) => wrong_shape(&innermost(d)),
        JsonRejection::JsonSyntaxError(_) => not_json(),
        JsonRejection::MissingJsonContentType(_) => ApiError::bad_request(format!("{NOT_THE_JSON}: it is not sent as JSON (content-type: application/json).")),
        _ if e.status() == StatusCode::PAYLOAD_TOO_LARGE => too_large(max),
        _ => ApiError::new(e.status(), format!("The request body could not be read: {}.", innermost(e))),
    }
}

/// A body read as bytes that could not be read (too large, cut off), on a
/// route that takes `max` bytes.
pub fn bytes_rejection(e: BytesRejection, max: usize) -> ApiError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        too_large(max)
    } else {
        ApiError::new(e.status(), format!("The request body could not be read: {}.", innermost(&e)))
    }
}

/// A body read by hand with `serde_json` that is not the JSON expected, in
/// the same words as `ApiJson`'s.
pub fn json_error(e: &serde_json::Error) -> ApiError {
    match e.classify() {
        serde_json::error::Category::Data => wrong_shape(&innermost(e)),
        _ => not_json(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use tower::ServiceExt;

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code)]
    struct Body {
        name: String,
    }

    async fn send(body: String, content_type: &str) -> (u16, String) {
        let app = with_body_limit(axum::Router::new().route("/x", post(|ApiJson(b): ApiJson<Body>| async move { b.name })), 1024);
        let req = axum::http::Request::post("/x").header("content-type", content_type).body(axum::body::Body::from(body)).unwrap();
        let res = app.oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        (status, String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
    }

    fn error(body: &str) -> String {
        serde_json::from_str::<serde_json::Value>(body).unwrap()["error"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_gets_a_plain_sentence() {
        assert_eq!(send(r#"{"name": "ok"}"#.into(), "application/json").await, (200, "ok".to_string()));
        let (status, body) = send("{not json".into(), "application/json").await;
        assert_eq!((status, error(&body).as_str()), (400, "The request body is not the JSON this route expects: it is not valid JSON."));
        let (status, body) = send(r#"{"name": 3}"#.into(), "application/json").await;
        let e = error(&body);
        assert_eq!(status, 400);
        assert!(e.starts_with("The request body is not the JSON this route expects: a field is missing or has the wrong type (") && e.contains("invalid type"), "{e}");
        assert!(!e.contains("Failed to deserialize"), "{e}");
        let (status, body) = send("{}".into(), "application/json").await;
        assert!(status == 400 && error(&body).contains("missing field `name`"), "{body}");
        let (status, body) = send(format!(r#"{{"name": "{}"}}"#, "x".repeat(2000)), "application/json").await;
        assert_eq!((status, error(&body).as_str()), (413, "The request is too large (over 1 KB)."));
        assert_eq!(too_large(crate::tools::fetch_diff::MAX_DIFF_BYTES + 256 * 1024).message, "The request is too large (over 4 MB). Review a smaller change.");
        let (status, body) = send(r#"{"name": "ok"}"#.into(), "text/plain").await;
        assert!(status == 415 || status == 400, "{status}");
        assert!(error(&body).contains("not sent as JSON"), "{body}");
        // A body read by hand says the same.
        let e = serde_json::from_str::<Body>("{nope").unwrap_err();
        assert_eq!(json_error(&e).message, "The request body is not the JSON this route expects: it is not valid JSON.");
        let e = serde_json::from_str::<Body>(r#"{"name": []}"#).unwrap_err();
        assert!(json_error(&e).message.contains("a field is missing or has the wrong type (invalid type"));
    }
}
