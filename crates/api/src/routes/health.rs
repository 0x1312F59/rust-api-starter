use axum::{Json, extract::State, http::StatusCode};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::HealthResponse,
    error::{ApiError, ApiResult, ProblemDetails},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(live))
        .routes(routes!(ready))
}

/// Liveness probe: the process is up. Never touches the database.
#[utoipa::path(
    get,
    path = "/health/live",
    tag = "Health",
    responses((status = 200, description = "Process is alive", body = HealthResponse))
)]
pub async fn live() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        backend: None,
    })
}

/// Readiness probe: the database answers a ping.
#[utoipa::path(
    get,
    path = "/health/ready",
    tag = "Health",
    responses(
        (status = 200, description = "Ready to serve traffic", body = HealthResponse),
        (status = 503, description = "Database unreachable", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn ready(State(state): State<AppState>) -> ApiResult<Json<HealthResponse>> {
    let db = &state.services.repos.db;
    db.ping().await.map_err(|e| {
        tracing::warn!(error = %e, "readiness check failed");
        ApiError::Request(
            StatusCode::SERVICE_UNAVAILABLE,
            "database unreachable".into(),
        )
    })?;
    Ok(Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        backend: Some(db.backend()),
    }))
}
