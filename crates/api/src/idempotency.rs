//! `Idempotency-Key` support for authenticated `POST` requests.
//!
//! A client that may retry a create call (after a timeout, a dropped
//! connection, ...) sends a unique `Idempotency-Key` header. The first
//! request runs normally and its response is stored; a retry with the same
//! key and the same request gets the stored response back, with
//! `Idempotent-Replayed: true`, instead of creating a second resource.
//!
//! * Keys are scoped per user, so two users cannot collide or read each
//!   other's responses.
//! * The same key with a different method, path or body is rejected (`422`).
//! * A retry while the first request is still running gets `409`.
//! * Server errors (`5xx`) are not stored: the key is released and the
//!   client may retry.
//!
//! Requests without the header, without a valid bearer token, or with
//! methods other than `POST` pass through untouched.

use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::TimeDelta;
use domain::{IdempotencyRecord, time};
use sha2::{Digest, Sha256};

use crate::{error::ProblemDetails, state::AppState};

pub const HEADER: HeaderName = HeaderName::from_static("idempotency-key");
pub const REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");
const MAX_KEY_LEN: usize = 255;

fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        // Length prefix keeps ("ab","c") and ("a","bc") apart.
        h.update((p.len() as u64).to_be_bytes());
        h.update(p);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn problem(status: StatusCode, detail: &str) -> Response {
    ProblemDetails::new(status, Some(detail.to_owned())).into_response_with(status)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

pub async fn idempotency(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.method() != Method::POST || !req.uri().path().starts_with("/api/") {
        return next.run(req).await;
    }
    let Some(raw_key) = req.headers().get(&HEADER) else {
        return next.run(req).await;
    };
    let Some(client_key) = raw_key
        .to_str()
        .ok()
        .filter(|k| !k.is_empty() && k.len() <= MAX_KEY_LEN)
        .map(str::to_owned)
    else {
        return problem(
            StatusCode::BAD_REQUEST,
            "Idempotency-Key must be 1-255 visible ASCII characters",
        );
    };
    // Anonymous or invalid tokens: let the handler produce its 401.
    let Some(claims) = bearer(req.headers()).and_then(|t| state.services.auth.decode(t).ok())
    else {
        return next.run(req).await;
    };

    let (parts, body) = req.into_parts();
    let limit = state.config.server.body_limit_bytes;
    let Ok(body) = to_bytes(body, limit).await else {
        return problem(StatusCode::PAYLOAD_TOO_LARGE, "request body is too large");
    };
    let path = parts
        .uri
        .path_and_query()
        .map_or(parts.uri.path(), |p| p.as_str());
    let key = sha256_hex(&[claims.sub.as_bytes(), client_key.as_bytes()]);
    let fingerprint = sha256_hex(&[parts.method.as_str().as_bytes(), path.as_bytes(), &body]);

    let now = time::now();
    let record = IdempotencyRecord {
        key: key.clone(),
        fingerprint: fingerprint.clone(),
        status: None,
        content_type: None,
        body: None,
        created_at: now,
        expires_at: now + TimeDelta::seconds(state.config.security.idempotency_ttl_secs),
    };
    let repo = &state.services.repos.idempotency;
    match repo.begin(&record).await {
        Ok(None) => {}
        Ok(Some(existing)) => return replay(existing, &fingerprint),
        Err(e) => {
            tracing::error!(error = %e, "idempotency lookup failed");
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        }
    }

    let res = next.run(Request::from_parts(parts, Body::from(body))).await;
    let status = res.status();
    if status.is_server_error() {
        if let Err(e) = repo.release(&key).await {
            tracing::error!(error = %e, "releasing idempotency key failed");
        }
        return res;
    }

    let (mut res_parts, res_body) = res.into_parts();
    let bytes = match to_bytes(res_body, usize::MAX).await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(error = %e, "reading response for idempotency failed");
            let _ = repo.release(&key).await;
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        }
    };
    let content_type = res_parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    match std::str::from_utf8(&bytes) {
        Ok(text) => {
            if let Err(e) = repo
                .complete(&key, status.as_u16(), content_type, text)
                .await
            {
                tracing::error!(error = %e, "storing idempotent response failed");
            }
        }
        // Only text responses (JSON) are stored; release otherwise.
        Err(_) => {
            let _ = repo.release(&key).await;
        }
    }
    res_parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(res_parts, Body::from(bytes))
}

fn replay(existing: IdempotencyRecord, fingerprint: &str) -> Response {
    if existing.fingerprint != fingerprint {
        return problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Idempotency-Key was already used with a different request",
        );
    }
    let (Some(status), Some(body)) = (existing.status, existing.body) else {
        return problem(
            StatusCode::CONFLICT,
            "a request with this Idempotency-Key is still being processed",
        );
    };
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let mut res = (status, Bytes::from(body)).into_response();
    if let Some(ct) = existing
        .content_type
        .and_then(|c| HeaderValue::from_str(&c).ok())
    {
        res.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    res.headers_mut()
        .insert(REPLAYED, HeaderValue::from_static("true"));
    res
}
