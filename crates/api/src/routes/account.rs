//! Self-service account endpoints: email verification, password reset and
//! change, sessions.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    dto::{
        ChangePasswordRequest, ForgotPasswordRequest, ResetPasswordRequest, SessionResponse,
        UserResponse, VerifyEmailRequest,
    },
    error::{ApiResult, ProblemDetails},
    extract::{AuthUser, ValidJson},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(verify_email))
        .routes(routes!(resend_verification))
        .routes(routes!(forgot_password))
        .routes(routes!(reset_password))
        .routes(routes!(change_password))
        .routes(routes!(list_sessions))
        .routes(routes!(revoke_session))
        .routes(routes!(logout_all))
}

/// Confirm an email address with the token from the verification email.
#[utoipa::path(
    post,
    path = "/auth/verify-email",
    tag = "Account",
    request_body = VerifyEmailRequest,
    responses(
        (status = 200, description = "Email verified", body = UserResponse),
        (status = 422, description = "Invalid or expired link", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn verify_email(
    State(state): State<AppState>,
    ValidJson(req): ValidJson<VerifyEmailRequest>,
) -> ApiResult<Json<UserResponse>> {
    let user = state.services.account.verify_email(&req.token).await?;
    Ok(Json(user.into()))
}

/// Send a new verification email to the caller. Earlier links stop working.
#[utoipa::path(
    post,
    path = "/auth/verify-email/resend",
    tag = "Account",
    security(("bearer_auth" = [])),
    responses(
        (status = 202, description = "Email queued"),
        (status = 409, description = "Email already verified", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn resend_verification(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<StatusCode> {
    state
        .services
        .account
        .resend_verification(&auth.actor)
        .await?;
    Ok(StatusCode::ACCEPTED)
}

/// Email a password reset link.
///
/// Always answers `202`, whether or not the address is registered, so the
/// endpoint cannot be used to find out who has an account.
#[utoipa::path(
    post,
    path = "/auth/forgot-password",
    tag = "Account",
    request_body = ForgotPasswordRequest,
    responses(
        (status = 202, description = "If the account exists, an email is on its way"),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn forgot_password(
    State(state): State<AppState>,
    ValidJson(req): ValidJson<ForgotPasswordRequest>,
) -> ApiResult<StatusCode> {
    state.services.account.forgot_password(&req.email).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Choose a new password with the token from the reset email.
///
/// Signs out every session of the account.
#[utoipa::path(
    post,
    path = "/auth/reset-password",
    tag = "Account",
    request_body = ResetPasswordRequest,
    responses(
        (status = 204, description = "Password changed"),
        (status = 422, description = "Invalid or expired link, or weak password", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn reset_password(
    State(state): State<AppState>,
    ValidJson(req): ValidJson<ResetPasswordRequest>,
) -> ApiResult<StatusCode> {
    state
        .services
        .account
        .reset_password(&req.token, &req.password)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Change the caller's password.
///
/// Every other session is signed out; the current one stays logged in.
#[utoipa::path(
    post,
    path = "/auth/change-password",
    tag = "Account",
    security(("bearer_auth" = [])),
    request_body = ChangePasswordRequest,
    responses(
        (status = 204, description = "Password changed"),
        (status = 422, description = "Wrong current password or weak new one", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn change_password(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidJson(req): ValidJson<ChangePasswordRequest>,
) -> ApiResult<StatusCode> {
    state
        .services
        .account
        .change_password(&auth.actor, &req.current_password, &req.new_password)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The caller's logged-in devices, most recently used first.
#[utoipa::path(
    get,
    path = "/auth/sessions",
    tag = "Account",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Active sessions", body = Vec<SessionResponse>))
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Json<Vec<SessionResponse>>> {
    let sessions = state.services.account.sessions(&auth.actor).await?;
    Ok(Json(sessions.into_iter().map(Into::into).collect()))
}

/// Sign out one device.
///
/// Its refresh token stops working immediately; an access token it already
/// holds stays valid until it expires (`jwt.access_ttl_secs`).
#[utoipa::path(
    delete,
    path = "/auth/sessions/{id}",
    tag = "Account",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "Session id")),
    responses(
        (status = 204, description = "Session signed out"),
        (status = 404, description = "No such active session", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn revoke_session(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state
        .services
        .account
        .revoke_session(&auth.actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sign out every device, including this one.
#[utoipa::path(
    post,
    path = "/auth/logout-all",
    tag = "Account",
    security(("bearer_auth" = [])),
    responses((status = 204, description = "All sessions signed out"))
)]
pub async fn logout_all(State(state): State<AppState>, auth: AuthUser) -> ApiResult<StatusCode> {
    state.services.account.logout_all(&auth.actor).await?;
    Ok(StatusCode::NO_CONTENT)
}
