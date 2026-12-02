//! Every error leaves the API as an RFC 9457 "problem details" document with
//! content type `application/problem+json`.

use std::collections::BTreeMap;

use application::ServiceError;
use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

/// RFC 9457 problem details.
#[derive(Debug, Serialize, ToSchema)]
#[schema(example = json!({
    "type": "about:blank",
    "title": "Unprocessable Entity",
    "status": 422,
    "detail": "request validation failed",
    "errors": { "email": ["must be a valid email address"] }
}))]
pub struct ProblemDetails {
    /// Problem type URI; `about:blank` means the HTTP status says it all.
    #[serde(rename = "type")]
    pub kind: String,
    /// Short summary (the HTTP reason phrase).
    pub title: String,
    pub status: u16,
    /// Human-readable explanation of this occurrence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Per-field validation messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<BTreeMap<String, Vec<String>>>,
}

impl ProblemDetails {
    pub fn new(status: StatusCode, detail: impl Into<Option<String>>) -> Self {
        Self {
            kind: "about:blank".into(),
            title: status.canonical_reason().unwrap_or("Error").into(),
            status: status.as_u16(),
            detail: detail.into(),
            errors: None,
        }
    }

    pub fn into_response_with(self, status: StatusCode) -> Response {
        let mut res = (status, Json(self)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        if status == StatusCode::UNAUTHORIZED {
            res.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        res
    }
}

/// Error type returned by handlers.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(transparent)]
    Service(#[from] ServiceError),
    /// Malformed request (bad JSON, bad cursor, ...).
    #[error("{1}")]
    Request(StatusCode, String),
    /// Field-level validation failures.
    #[error("request validation failed")]
    Fields(BTreeMap<String, Vec<String>>),
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::Request(StatusCode::BAD_REQUEST, msg.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::Request(StatusCode::NOT_FOUND, msg.into())
    }
}

impl From<validator::ValidationErrors> for ApiError {
    fn from(errs: validator::ValidationErrors) -> Self {
        let fields = errs
            .field_errors()
            .into_iter()
            .map(|(field, list)| {
                let messages = list
                    .iter()
                    .map(|e| {
                        e.message
                            .as_ref()
                            .map_or_else(|| e.code.to_string(), ToString::to_string)
                    })
                    .collect();
                (field.to_string(), messages)
            })
            .collect();
        Self::Fields(fields)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, detail) = match self {
            ApiError::Fields(fields) => {
                let mut p = ProblemDetails::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Some("request validation failed".to_owned()),
                );
                p.errors = Some(fields);
                return p.into_response_with(StatusCode::UNPROCESSABLE_ENTITY);
            }
            ApiError::Request(status, msg) => (status, msg),
            ApiError::Service(err) => match err {
                ServiceError::Validation(m) => (StatusCode::UNPROCESSABLE_ENTITY, m),
                e @ ServiceError::InvalidCredentials => (StatusCode::UNAUTHORIZED, e.to_string()),
                ServiceError::Unauthorized(m) => (StatusCode::UNAUTHORIZED, m),
                ServiceError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
                e @ ServiceError::NotFound(_) => (StatusCode::NOT_FOUND, e.to_string()),
                ServiceError::Conflict(m) => (StatusCode::CONFLICT, m),
                ServiceError::Internal(m) => {
                    // Log the cause, return nothing internal to the client.
                    tracing::error!(error = %m, "internal error");
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "an unexpected error occurred".into(),
                    )
                }
            },
        };
        ProblemDetails::new(status, Some(detail)).into_response_with(status)
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Fallback for unknown routes.
pub async fn not_found() -> ApiError {
    ApiError::not_found("no route matches this path")
}
