use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Generates a new time-ordered identifier (UUID v7).
///
/// Because v7 ids sort by creation time, they double as the pagination cursor
/// on every backend: ordering by id is ordering by creation time.
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

/// Implements `as_str` / `FromStr` for enums stored as plain strings, which
/// keeps the schema portable (no PostgreSQL enum types, no MySQL `ENUM`).
macro_rules! string_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }
        }

        impl std::str::FromStr for $name {
            type Err = UnknownVariant;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($text => Ok($name::$variant),)+
                    other => Err(UnknownVariant(format!(
                        concat!("unknown ", stringify!($name), " `{}`"), other
                    ))),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

/// Returned when a stored string does not match any enum variant.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct UnknownVariant(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Admin,
}
string_enum!(Role { User => "user", Admin => "admin" });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    InProgress,
    Done,
}
string_enum!(TaskStatus { Todo => "todo", InProgress => "in_progress", Done => "done" });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Low,
    Medium,
    High,
}
string_enum!(TaskPriority { Low => "low", Medium => "medium", High => "high" });

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    /// Always stored lower-cased and trimmed.
    pub email: String,
    pub password_hash: String,
    pub name: String,
    pub role: Role,
    pub is_active: bool,
    /// Set once the user proves they own the address.
    pub email_verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A refresh token. Only the SHA-256 hash of the token is persisted, so a
/// leaked database does not leak usable tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
///
/// A *session* is the chain of tokens produced by rotation: every token in
/// the chain shares `session_id`, and at most one of them is unrevoked.
pub struct RefreshToken {
    pub id: Uuid,
    pub user_id: Uuid,
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// When this token was issued (i.e. the session's last activity).
    pub created_at: DateTime<Utc>,
    pub session_id: Uuid,
    /// When the session began (the login).
    pub session_started_at: DateTime<Utc>,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenPurpose {
    VerifyEmail,
    ResetPassword,
}
string_enum!(TokenPurpose { VerifyEmail => "verify_email", ResetPassword => "reset_password" });

/// Single-use token sent by email (verification, password reset). Only the
/// hash is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneTimeToken {
    pub id: Uuid,
    pub user_id: Uuid,
    pub purpose: TokenPurpose,
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Pending,
    Running,
    Done,
    Failed,
}
string_enum!(JobStatus { Pending => "pending", Running => "running", Done => "done", Failed => "failed" });

/// A unit of background work, persisted in the same database as everything
/// else so enqueueing needs no extra infrastructure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: Uuid,
    /// Handler name, e.g. `email.send`.
    pub kind: String,
    /// JSON payload for the handler.
    pub payload: String,
    pub status: JobStatus,
    /// Times the job has been claimed so far.
    pub attempts: u32,
    pub max_attempts: u32,
    /// Not claimed before this time (used for retry backoff).
    pub run_at: DateTime<Utc>,
    /// While running: the claim expires at this time, after which another
    /// worker may take the job over (the first one is assumed dead).
    pub locked_until: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A stored response for an `Idempotency-Key`. `status == None` means the
/// first request with this key is still being processed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    /// Hash of (caller, client key).
    pub key: String,
    /// Hash of (method, path, body) of the first request.
    pub fingerprint: String,
    pub status: Option<u16>,
    pub content_type: Option<String>,
    pub body: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: Uuid,
    pub project_id: Uuid,
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub due_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// Filter for listing projects.
#[derive(Debug, Clone, Default)]
pub struct ProjectFilter {
    /// Case-insensitive substring match on the name.
    pub q: Option<String>,
}

/// Filter for listing tasks.
#[derive(Debug, Clone, Default)]
pub struct TaskFilter {
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    /// Case-insensitive substring match on the title.
    pub q: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip_through_strings() {
        for s in TaskStatus::ALL {
            assert_eq!(s.as_str().parse::<TaskStatus>(), Ok(*s));
        }
        for p in TaskPriority::ALL {
            assert_eq!(p.as_str().parse::<TaskPriority>(), Ok(*p));
        }
        for p in TokenPurpose::ALL {
            assert_eq!(p.as_str().parse::<TokenPurpose>(), Ok(*p));
        }
        for j in JobStatus::ALL {
            assert_eq!(j.as_str().parse::<JobStatus>(), Ok(*j));
        }
        for r in Role::ALL {
            assert_eq!(r.as_str().parse::<Role>(), Ok(*r));
        }
        assert!("nope".parse::<Role>().is_err());
    }

    #[test]
    fn ids_are_time_ordered() {
        let a = new_id();
        let b = new_id();
        assert!(a < b);
    }
}
