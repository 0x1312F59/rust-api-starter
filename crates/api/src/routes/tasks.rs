use application::{NewTask, TaskPatch};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use domain::TaskFilter;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    dto::{
        CreateTaskRequest, PageResponse, TaskListQuery, TaskResponse, UpdateTaskRequest, non_blank,
    },
    error::{ApiResult, ProblemDetails},
    extract::{AuthUser, ValidJson, ValidQuery},
    routes::PROBLEM,
    state::AppState,
};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_tasks, create_task))
        .routes(routes!(get_task, update_task, delete_task))
}

/// List tasks of a project, with optional filters.
#[utoipa::path(
    get,
    path = "/projects/{project_id}/tasks",
    tag = "Tasks",
    params(("project_id" = Uuid, Path, description = "Project id"), TaskListQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "A page of tasks", body = PageResponse<TaskResponse>),
        (status = 400, description = "Invalid cursor or query", body = ProblemDetails, content_type = PROBLEM),
        (status = 404, description = "No such project", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid query parameter", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn list_tasks(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
    ValidQuery(query): ValidQuery<TaskListQuery>,
) -> ApiResult<Json<PageResponse<TaskResponse>>> {
    let filter = TaskFilter {
        status: query.status,
        priority: query.priority,
        q: non_blank(query.q.as_deref()),
    };
    let page = state
        .services
        .tasks
        .list(&auth.actor, project_id, &filter, &query.page_request()?)
        .await?;
    Ok(Json(PageResponse::from_page(page, TaskResponse::from)))
}

/// Create a task in a project.
#[utoipa::path(
    post,
    path = "/projects/{project_id}/tasks",
    tag = "Tasks",
    params(("project_id" = Uuid, Path, description = "Project id")),
    request_body = CreateTaskRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 201, description = "Task created", body = TaskResponse),
        (status = 404, description = "No such project", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn create_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
    ValidJson(req): ValidJson<CreateTaskRequest>,
) -> ApiResult<(StatusCode, Json<TaskResponse>)> {
    let input = NewTask {
        title: req.title,
        description: req.description,
        status: req.status,
        priority: req.priority,
        due_at: req.due_at,
    };
    let task = state
        .services
        .tasks
        .create(&auth.actor, project_id, input)
        .await?;
    Ok((StatusCode::CREATED, Json(task.into())))
}

/// Get a task.
#[utoipa::path(
    get,
    path = "/projects/{project_id}/tasks/{task_id}",
    tag = "Tasks",
    params(
        ("project_id" = Uuid, Path, description = "Project id"),
        ("task_id" = Uuid, Path, description = "Task id"),
    ),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "The task", body = TaskResponse),
        (status = 404, description = "No such project or task", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn get_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((project_id, task_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<TaskResponse>> {
    let task = state
        .services
        .tasks
        .get(&auth.actor, project_id, task_id)
        .await?;
    Ok(Json(task.into()))
}

/// Partially update a task.
#[utoipa::path(
    patch,
    path = "/projects/{project_id}/tasks/{task_id}",
    tag = "Tasks",
    params(
        ("project_id" = Uuid, Path, description = "Project id"),
        ("task_id" = Uuid, Path, description = "Task id"),
    ),
    request_body = UpdateTaskRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Updated task", body = TaskResponse),
        (status = 404, description = "No such project or task", body = ProblemDetails, content_type = PROBLEM),
        (status = 422, description = "Invalid input", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn update_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((project_id, task_id)): Path<(Uuid, Uuid)>,
    ValidJson(req): ValidJson<UpdateTaskRequest>,
) -> ApiResult<Json<TaskResponse>> {
    let patch = TaskPatch {
        title: req.title,
        description: req.description,
        status: req.status,
        priority: req.priority,
        due_at: req.due_at,
    };
    let task = state
        .services
        .tasks
        .update(&auth.actor, project_id, task_id, patch)
        .await?;
    Ok(Json(task.into()))
}

/// Soft-delete a task.
#[utoipa::path(
    delete,
    path = "/projects/{project_id}/tasks/{task_id}",
    tag = "Tasks",
    params(
        ("project_id" = Uuid, Path, description = "Project id"),
        ("task_id" = Uuid, Path, description = "Task id"),
    ),
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "Task deleted"),
        (status = 404, description = "No such project or task", body = ProblemDetails, content_type = PROBLEM),
    )
)]
pub async fn delete_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((project_id, task_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    state
        .services
        .tasks
        .delete(&auth.actor, project_id, task_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
