use application::{NewProject, ProjectPatch};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use domain::ProjectFilter;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    dto::{
        CreateProjectRequest, PageResponse, ProjectListQuery, ProjectResponse,
        UpdateProjectRequest, non_blank,
    },
    error::{ApiResult, ProblemDetails},
    extract::{AuthUser, ValidJson, ValidQuery},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_projects, create_project))
        .routes(routes!(get_project, update_project, delete_project))
}

/// List the caller's projects.
#[utoipa::path(
    get,
    path = "/projects",
    tag = "Projects",
    params(ProjectListQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "A page of projects", body = PageResponse<ProjectResponse>),
        (status = 400, description = "Invalid cursor or query", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid query parameter", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn list_projects(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidQuery(query): ValidQuery<ProjectListQuery>,
) -> ApiResult<Json<PageResponse<ProjectResponse>>> {
    let filter = ProjectFilter {
        q: non_blank(query.q.as_deref()),
    };
    let page = state
        .services
        .projects
        .list(&auth.actor, &filter, &query.page_request()?)
        .await?;
    Ok(Json(PageResponse::from_page(page, ProjectResponse::from)))
}

/// Create a project owned by the caller.
#[utoipa::path(
    post,
    path = "/projects",
    tag = "Projects",
    request_body = CreateProjectRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 201, description = "Project created", body = ProjectResponse),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn create_project(
    State(state): State<AppState>,
    auth: AuthUser,
    ValidJson(req): ValidJson<CreateProjectRequest>,
) -> ApiResult<(StatusCode, Json<ProjectResponse>)> {
    let input = NewProject {
        name: req.name,
        description: req.description,
    };
    let project = state.services.projects.create(&auth.actor, input).await?;
    Ok((StatusCode::CREATED, Json(project.into())))
}

/// Get a project. Owners and admins only; others get `404`.
#[utoipa::path(
    get,
    path = "/projects/{id}",
    tag = "Projects",
    params(("id" = Uuid, Path, description = "Project id")),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "The project", body = ProjectResponse),
        (status = 404, description = "No such project", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn get_project(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ProjectResponse>> {
    let project = state.services.projects.get(&auth.actor, id).await?;
    Ok(Json(project.into()))
}

/// Partially update a project.
#[utoipa::path(
    patch,
    path = "/projects/{id}",
    tag = "Projects",
    params(("id" = Uuid, Path, description = "Project id")),
    request_body = UpdateProjectRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Updated project", body = ProjectResponse),
        (status = 404, description = "No such project", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn update_project(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    ValidJson(req): ValidJson<UpdateProjectRequest>,
) -> ApiResult<Json<ProjectResponse>> {
    let patch = ProjectPatch {
        name: req.name,
        description: req.description,
    };
    let project = state
        .services
        .projects
        .update(&auth.actor, id, patch)
        .await?;
    Ok(Json(project.into()))
}

/// Soft-delete a project and all of its tasks.
#[utoipa::path(
    delete,
    path = "/projects/{id}",
    tag = "Projects",
    params(("id" = Uuid, Path, description = "Project id")),
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "Project deleted"),
        (status = 404, description = "No such project", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn delete_project(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.services.projects.delete(&auth.actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
