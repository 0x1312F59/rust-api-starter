use axum::{
    Json,
    extract::{Path, State},
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    dto::{PageQuery, PageResponse, UpdateUserRequest, UserResponse},
    error::{ApiResult, ProblemDetails},
    extract::{AuthUser, ValidJson, ValidQuery},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_users))
        .routes(routes!(get_user, update_user))
}

/// List all users (admin).
#[utoipa::path(
    get,
    path = "/users",
    tag = "Users",
    params(PageQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "A page of users", body = PageResponse<UserResponse>),
        (status = 400, description = "Invalid cursor or query", body = ProblemDetails, content_type = PROBLEM),
        (status = 403, description = "Admin role required", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn list_users(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidQuery(query): ValidQuery<PageQuery>,
) -> ApiResult<Json<PageResponse<UserResponse>>> {
    let page = state
        .services
        .users
        .list(&auth.actor, &query.page_request()?)
        .await?;
    Ok(Json(PageResponse::from_page(page, UserResponse::from)))
}

/// Get a user. Admins can read anyone, users only themselves.
#[utoipa::path(
    get,
    path = "/users/{id}",
    tag = "Users",
    params(("id" = Uuid, Path, description = "User id")),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "The user", body = UserResponse),
        (status = 404, description = "No such user, or not visible to the caller", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn get_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<UserResponse>> {
    let user = state.services.users.get(&auth.actor, id).await?;
    Ok(Json(user.into()))
}

/// Change a user's name, role or active flag (admin).
///
/// Deactivating a user revokes all their refresh tokens; their access tokens
/// stop working immediately because every request re-checks the account.
#[utoipa::path(
    patch,
    path = "/users/{id}",
    tag = "Users",
    params(("id" = Uuid, Path, description = "User id")),
    request_body = UpdateUserRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Updated user", body = UserResponse),
        (status = 403, description = "Admin role required", body = ProblemDetails, content_type = PROBLEM),
        (status = 404, description = "No such user", body = ProblemDetails, content_type = PROBLEM),
        (status = 409, description = "Admins cannot demote or deactivate themselves", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn update_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    ValidJson(req): ValidJson<UpdateUserRequest>,
) -> ApiResult<Json<UserResponse>> {
    let patch = application::UserPatch {
        name: req.name,
        role: req.role,
        is_active: req.is_active,
    };
    let user = state.services.users.update(&auth.actor, id, patch).await?;
    Ok(Json(user.into()))
}
