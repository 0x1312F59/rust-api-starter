//! Request and response bodies. Every type here derives `ToSchema` (or
//! `IntoParams`) so it appears in the OpenAPI document exactly as it is
//! (de)serialized.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use domain::{Page, PageRequest, Project, Role, SortDir, Task, TaskPriority, TaskStatus, User};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use validator::Validate;

use crate::error::ApiError;

// ---------------------------------------------------------------- pagination

/// Sort order over creation time.
#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
pub enum Sort {
    /// Oldest first.
    #[serde(rename = "created_at")]
    CreatedAt,
    /// Newest first (default).
    #[default]
    #[serde(rename = "-created_at")]
    CreatedAtDesc,
}

/// A page of results with an opaque cursor for the next page.
#[derive(Debug, Serialize, ToSchema)]
pub struct PageResponse<T> {
    pub items: Vec<T>,
    /// Pass as `cursor` to fetch the next page; `null` on the last page.
    #[schema(example = "AZrVHmnTd0KNe5Xr8w3Glw")]
    pub next_cursor: Option<String>,
}

impl<T> PageResponse<T> {
    pub fn from_page<D>(page: Page<D>, f: impl FnMut(D) -> T) -> Self {
        let next_cursor = page.next_after.map(encode_cursor);
        Self {
            items: page.items.into_iter().map(f).collect(),
            next_cursor,
        }
    }
}

/// Cursors are the base64url of the last item's UUID v7. They are opaque to
/// clients, so the encoding can change without breaking the contract.
pub fn encode_cursor(id: Uuid) -> String {
    URL_SAFE_NO_PAD.encode(id.as_bytes())
}

pub fn decode_cursor(cursor: &str) -> Result<Uuid, ApiError> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|b| Uuid::from_slice(&b).ok())
        .ok_or_else(|| ApiError::bad_request("invalid cursor"))
}

fn page_request(
    limit: Option<u64>,
    cursor: Option<&str>,
    sort: Option<Sort>,
) -> Result<PageRequest, ApiError> {
    let after = cursor.map(decode_cursor).transpose()?;
    let dir = match sort.unwrap_or_default() {
        Sort::CreatedAt => SortDir::Asc,
        Sort::CreatedAtDesc => SortDir::Desc,
    };
    Ok(PageRequest::new(limit, after, dir))
}

/// Pagination parameters shared by every list endpoint.
#[derive(Debug, Deserialize, IntoParams, Validate)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// Items per page (1-100, default 20).
    #[validate(range(min = 1, max = 100, message = "must be between 1 and 100"))]
    #[param(minimum = 1, maximum = 100, example = 20)]
    pub limit: Option<u64>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
    /// `created_at` (oldest first) or `-created_at` (newest first, default).
    #[param(inline)]
    pub sort: Option<Sort>,
}

impl PageQuery {
    pub fn page_request(&self) -> Result<PageRequest, ApiError> {
        page_request(self.limit, self.cursor.as_deref(), self.sort)
    }
}

#[derive(Debug, Deserialize, IntoParams, Validate)]
#[into_params(parameter_in = Query)]
pub struct ProjectListQuery {
    #[validate(range(min = 1, max = 100, message = "must be between 1 and 100"))]
    #[param(minimum = 1, maximum = 100, example = 20)]
    pub limit: Option<u64>,
    pub cursor: Option<String>,
    #[param(inline)]
    pub sort: Option<Sort>,
    /// Case-insensitive search in the project name.
    #[validate(length(max = 100, message = "must be at most 100 characters"))]
    pub q: Option<String>,
}

impl ProjectListQuery {
    pub fn page_request(&self) -> Result<PageRequest, ApiError> {
        page_request(self.limit, self.cursor.as_deref(), self.sort)
    }
}

#[derive(Debug, Deserialize, IntoParams, Validate)]
#[into_params(parameter_in = Query)]
pub struct TaskListQuery {
    #[validate(range(min = 1, max = 100, message = "must be between 1 and 100"))]
    #[param(minimum = 1, maximum = 100, example = 20)]
    pub limit: Option<u64>,
    pub cursor: Option<String>,
    #[param(inline)]
    pub sort: Option<Sort>,
    /// Case-insensitive search in the task title.
    #[validate(length(max = 100, message = "must be at most 100 characters"))]
    pub q: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
}

impl TaskListQuery {
    pub fn page_request(&self) -> Result<PageRequest, ApiError> {
        page_request(self.limit, self.cursor.as_deref(), self.sort)
    }
}

/// Distinguishes "field absent" (`None`) from "field is null" (`Some(None)`)
/// in PATCH bodies, so clients can clear nullable fields.
pub fn nullable<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

/// Treats blank query values (`?q=`) as absent.
pub fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

// ---------------------------------------------------------------- auth

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct RegisterRequest {
    #[validate(email(message = "must be a valid email address"), length(max = 254))]
    #[schema(example = "jane@example.com")]
    pub email: String,
    #[validate(length(min = 8, max = 128, message = "must be 8-128 characters"))]
    #[schema(example = "correct-horse-battery", min_length = 8, max_length = 128)]
    pub password: String,
    #[validate(length(min = 1, max = 100, message = "must be 1-100 characters"))]
    #[schema(example = "Jane Doe")]
    pub name: String,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct LoginRequest {
    #[validate(length(min = 1, max = 254))]
    #[schema(example = "jane@example.com")]
    pub email: String,
    #[validate(length(min = 1, max = 128))]
    #[schema(example = "correct-horse-battery")]
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct RefreshRequest {
    /// The refresh token from login or a previous refresh.
    #[validate(length(min = 1, max = 512))]
    pub refresh_token: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TokenResponse {
    /// JWT to send as `Authorization: Bearer <token>`.
    pub access_token: String,
    #[schema(example = "Bearer")]
    pub token_type: &'static str,
    /// Access token lifetime in seconds.
    #[schema(example = 900)]
    pub expires_in: i64,
    /// Single-use token for `POST /api/v1/auth/refresh`.
    pub refresh_token: String,
    /// Refresh token lifetime in seconds.
    #[schema(example = 2_592_000)]
    pub refresh_expires_in: i64,
}

impl From<application::TokenPair> for TokenResponse {
    fn from(p: application::TokenPair) -> Self {
        Self {
            access_token: p.access_token,
            token_type: "Bearer",
            expires_in: p.access_expires_in,
            refresh_token: p.refresh_token,
            refresh_expires_in: p.refresh_expires_in,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct LoginResponse {
    pub user: UserResponse,
    #[serde(flatten)]
    pub tokens: TokenResponse,
}

// ---------------------------------------------------------------- account

/// A token from an email link.
#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct VerifyEmailRequest {
    #[validate(length(min = 1, max = 256))]
    pub token: String,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct ForgotPasswordRequest {
    #[validate(length(min = 1, max = 254))]
    #[schema(example = "jane@example.com")]
    pub email: String,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct ResetPasswordRequest {
    #[validate(length(min = 1, max = 256))]
    pub token: String,
    #[validate(length(min = 8, max = 128, message = "must be 8-128 characters"))]
    #[schema(min_length = 8, max_length = 128)]
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct ChangePasswordRequest {
    #[validate(length(min = 1, max = 128))]
    pub current_password: String,
    #[validate(length(min = 8, max = 128, message = "must be 8-128 characters"))]
    #[schema(min_length = 8, max_length = 128)]
    pub new_password: String,
}

/// A logged-in device.
#[derive(Debug, Serialize, ToSchema)]
pub struct SessionResponse {
    pub id: Uuid,
    /// When the user logged in on this device.
    pub started_at: DateTime<Utc>,
    /// Last login or token refresh.
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    /// `true` for the session making this request.
    pub current: bool,
}

impl From<application::Session> for SessionResponse {
    fn from(s: application::Session) -> Self {
        Self {
            id: s.id,
            started_at: s.started_at,
            last_seen_at: s.last_seen_at,
            expires_at: s.expires_at,
            user_agent: s.user_agent,
            ip: s.ip,
            current: s.current,
        }
    }
}

// ---------------------------------------------------------------- users

#[derive(Debug, Serialize, ToSchema)]
pub struct UserResponse {
    pub id: Uuid,
    #[schema(example = "jane@example.com")]
    pub email: String,
    #[schema(example = "Jane Doe")]
    pub name: String,
    pub role: Role,
    pub is_active: bool,
    /// When the email address was verified; `null` while unverified.
    pub email_verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<User> for UserResponse {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            email: u.email,
            name: u.name,
            role: u.role,
            is_active: u.is_active,
            email_verified_at: u.email_verified_at,
            created_at: u.created_at,
            updated_at: u.updated_at,
        }
    }
}

/// Admin-only user changes. Omitted fields are left unchanged.
#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct UpdateUserRequest {
    #[validate(length(min = 1, max = 100))]
    pub name: Option<String>,
    pub role: Option<Role>,
    /// `false` disables the account and revokes its refresh tokens.
    pub is_active: Option<bool>,
}

// ---------------------------------------------------------------- projects

#[derive(Debug, Serialize, ToSchema)]
pub struct ProjectResponse {
    pub id: Uuid,
    pub owner_id: Uuid,
    #[schema(example = "Website relaunch")]
    pub name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<Project> for ProjectResponse {
    fn from(p: Project) -> Self {
        Self {
            id: p.id,
            owner_id: p.owner_id,
            name: p.name,
            description: p.description,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct CreateProjectRequest {
    #[validate(length(min = 1, max = 120, message = "must be 1-120 characters"))]
    #[schema(example = "Website relaunch")]
    pub name: String,
    #[validate(length(max = 2000))]
    #[schema(example = "Q1 marketing site")]
    pub description: Option<String>,
}

/// Partial update. Omit a field to keep it; send `null` to clear
/// `description`.
#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct UpdateProjectRequest {
    #[validate(length(min = 1, max = 120, message = "must be 1-120 characters"))]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<String>, nullable)]
    pub description: Option<Option<String>>,
}

// ---------------------------------------------------------------- tasks

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskResponse {
    pub id: Uuid,
    pub project_id: Uuid,
    #[schema(example = "Write landing page copy")]
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub due_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<Task> for TaskResponse {
    fn from(t: Task) -> Self {
        Self {
            id: t.id,
            project_id: t.project_id,
            title: t.title,
            description: t.description,
            status: t.status,
            priority: t.priority,
            due_at: t.due_at,
            created_at: t.created_at,
            updated_at: t.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct CreateTaskRequest {
    #[validate(length(min = 1, max = 200, message = "must be 1-200 characters"))]
    #[schema(example = "Write landing page copy")]
    pub title: String,
    #[validate(length(max = 5000))]
    pub description: Option<String>,
    /// Defaults to `todo`.
    pub status: Option<TaskStatus>,
    /// Defaults to `medium`.
    pub priority: Option<TaskPriority>,
    pub due_at: Option<DateTime<Utc>>,
}

/// Partial update. Omit a field to keep it; send `null` to clear
/// `description` or `due_at`.
#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct UpdateTaskRequest {
    #[validate(length(min = 1, max = 200, message = "must be 1-200 characters"))]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<String>, nullable)]
    pub description: Option<Option<String>>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    #[serde(default, deserialize_with = "nullable")]
    #[schema(value_type = Option<DateTime<Utc>>, nullable)]
    pub due_at: Option<Option<DateTime<Utc>>>,
}

// ---------------------------------------------------------------- health

#[derive(Debug, Serialize, ToSchema)]
pub struct HealthResponse {
    #[schema(example = "ok")]
    pub status: &'static str,
    #[schema(example = "0.1.0")]
    pub version: &'static str,
    /// Storage backend in use (readiness only).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "postgres")]
    pub backend: Option<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trip() {
        let id = Uuid::now_v7();
        assert_eq!(decode_cursor(&encode_cursor(id)).unwrap(), id);
        assert!(decode_cursor("not-a-cursor").is_err());
    }

    #[test]
    fn patch_distinguishes_absent_from_null() {
        let absent: UpdateProjectRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.description, None);
        let null: UpdateProjectRequest = serde_json::from_str(r#"{"description":null}"#).unwrap();
        assert_eq!(null.description, Some(None));
        let set: UpdateProjectRequest = serde_json::from_str(r#"{"description":"x"}"#).unwrap();
        assert_eq!(set.description, Some(Some("x".into())));
    }
}
