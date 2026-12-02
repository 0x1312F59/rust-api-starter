use axum::{Json, extract::State, http::StatusCode};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::{
        LoginRequest, LoginResponse, RefreshRequest, RegisterRequest, TokenResponse, UserResponse,
    },
    error::{ApiResult, ProblemDetails},
    extract::{AuthUser, ClientInfo, ValidJson},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(register))
        .routes(routes!(login))
        .routes(routes!(refresh))
        .routes(routes!(logout))
        .routes(routes!(me))
}

/// Create an account.
///
/// New accounts always get the `user` role. Admins are created with the CLI
/// (`app create-admin`) or promoted by another admin. A verification email
/// is sent to the address.
#[utoipa::path(
    post,
    path = "/auth/register",
    tag = "Auth",
    request_body = RegisterRequest,
    responses(
        (status = 201, description = "Account created", body = UserResponse),
        (status = 409, description = "Email already registered", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn register(
    State(state): State<AppState>,
    ValidJson(req): ValidJson<RegisterRequest>,
) -> ApiResult<(StatusCode, Json<UserResponse>)> {
    let user = state
        .services
        .auth
        .register(&req.email, &req.password, &req.name)
        .await?;
    state.services.account.send_verification(&user).await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

/// Log in with email and password.
///
/// Returns a short-lived JWT access token and a refresh token. In Swagger UI,
/// paste `access_token` into **Authorize** to call protected endpoints.
#[utoipa::path(
    post,
    path = "/auth/login",
    tag = "Auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in", body = LoginResponse),
        (status = 401, description = "Wrong credentials or disabled account", body = ProblemDetails, content_type = PROBLEM),
        (status = 403, description = "Email not verified (only with `account.require_verified_email`)", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn login(
    State(state): State<AppState>,
    ClientInfo(meta): ClientInfo,
    ValidJson(req): ValidJson<LoginRequest>,
) -> ApiResult<Json<LoginResponse>> {
    let (user, pair) = state
        .services
        .auth
        .login(&req.email, &req.password, meta)
        .await?;
    Ok(Json(LoginResponse {
        user: user.into(),
        tokens: pair.into(),
    }))
}

/// Exchange a refresh token for a new token pair.
///
/// Refresh tokens are single-use: each call returns a new one and revokes the
/// old one. Presenting a token that was already used revokes every session of
/// that user (token theft detection).
#[utoipa::path(
    post,
    path = "/auth/refresh",
    tag = "Auth",
    request_body = RefreshRequest,
    responses(
        (status = 200, description = "New token pair", body = TokenResponse),
        (status = 401, description = "Invalid, expired or reused refresh token", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn refresh(
    State(state): State<AppState>,
    ClientInfo(meta): ClientInfo,
    ValidJson(req): ValidJson<RefreshRequest>,
) -> ApiResult<Json<TokenResponse>> {
    let pair = state
        .services
        .auth
        .refresh(&req.refresh_token, meta)
        .await?;
    Ok(Json(pair.into()))
}

/// Revoke a refresh token. Idempotent.
#[utoipa::path(
    post,
    path = "/auth/logout",
    tag = "Auth",
    request_body = RefreshRequest,
    responses(
        (status = 204, description = "Refresh token revoked"),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn logout(
    State(state): State<AppState>,
    ValidJson(req): ValidJson<RefreshRequest>,
) -> ApiResult<StatusCode> {
    state.services.auth.logout(&req.refresh_token).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The authenticated user.
#[utoipa::path(
    get,
    path = "/auth/me",
    tag = "Auth",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Current user", body = UserResponse))
)]
pub async fn me(auth: AuthUser) -> Json<UserResponse> {
    Json(auth.user.into())
}
