//! Responses in Hydrus's shape: every JSON body carries the API and
//! software versions, every response names the server, and errors are JSON
//! with the status code and an exception type.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::ApiError;

/// The Client API version this layer speaks and the Hydrus release whose
/// API it matches. Clients compare these against what they need.
pub const CLIENT_API_VERSION: u64 = 97;
pub const HYDRUS_VERSION: u64 = 697;

fn server_header() -> HeaderValue {
    HeaderValue::from_str(&format!("client api/{CLIENT_API_VERSION} ({HYDRUS_VERSION})"))
        .expect("ascii")
}

/// A JSON reply with the version envelope.
pub fn ok(mut body: Value) -> Response {
    if let Value::Object(m) = &mut body {
        m.insert("version".into(), json!(CLIENT_API_VERSION));
        m.insert("hydrus_version".into(), json!(HYDRUS_VERSION));
    }
    let mut res = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        Body::from(body.to_string()),
    )
        .into_response();
    res.headers_mut().insert(header::SERVER, server_header());
    res.headers_mut().insert("hydrus-server", server_header());
    res
}

/// A reply with no content of its own: just the envelope.
pub fn done() -> Response {
    ok(json!({}))
}

#[derive(Debug)]
pub struct HyError {
    pub status: StatusCode,
    pub message: String,
}

impl HyError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_IMPLEMENTED, message)
    }

    fn exception_type(&self) -> &'static str {
        match self.status {
            StatusCode::BAD_REQUEST => "BadRequestException",
            StatusCode::UNAUTHORIZED => "MissingCredentialsException",
            StatusCode::FORBIDDEN => "InsufficientCredentialsException",
            StatusCode::NOT_FOUND => "NotFoundException",
            StatusCode::NOT_IMPLEMENTED => "NotImplementedException",
            s if s.as_u16() == 419 => "SessionException",
            _ => "ServerException",
        }
    }
}

impl From<ApiError> for HyError {
    fn from(e: ApiError) -> Self {
        Self::new(e.status, e.message)
    }
}

impl From<hyrust_jobs::JobsError> for HyError {
    fn from(e: hyrust_jobs::JobsError) -> Self {
        ApiError::from(e).into()
    }
}

impl From<hyrust_library::LibraryError> for HyError {
    fn from(e: hyrust_library::LibraryError) -> Self {
        ApiError::from(e).into()
    }
}

impl IntoResponse for HyError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": self.message,
            "exception_type": self.exception_type(),
            "status_code": self.status.as_u16(),
            "version": CLIENT_API_VERSION,
            "hydrus_version": HYDRUS_VERSION,
        });
        let mut res = (
            self.status,
            [(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))],
            Body::from(body.to_string()),
        )
            .into_response();
        res.headers_mut().insert(header::SERVER, server_header());
        res
    }
}

pub type HyResult = Result<Response, HyError>;
