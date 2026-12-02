use domain::RepoError;

/// Errors returned by services. The HTTP layer maps each variant to a status
/// code; nothing here knows about HTTP.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// Input breaks a business rule (HTTP 422).
    #[error("{0}")]
    Validation(String),
    /// Wrong email or password (HTTP 401). Deliberately vague.
    #[error("invalid email or password")]
    InvalidCredentials,
    /// Missing, expired or revoked credentials (HTTP 401).
    #[error("{0}")]
    Unauthorized(String),
    /// Authenticated but not allowed (HTTP 403).
    #[error("{0}")]
    Forbidden(String),
    /// Resource missing, or not visible to the caller (HTTP 404).
    #[error("{0} not found")]
    NotFound(&'static str),
    /// Uniqueness or state conflict (HTTP 409).
    #[error("{0}")]
    Conflict(String),
    /// Anything unexpected (HTTP 500). The message is logged, not returned.
    #[error("internal error: {0}")]
    Internal(String),
}

pub type ServiceResult<T> = Result<T, ServiceError>;

impl From<RepoError> for ServiceError {
    fn from(err: RepoError) -> Self {
        match err {
            RepoError::Conflict(what) => Self::Conflict(format!("duplicate value ({what})")),
            RepoError::NotFound => Self::NotFound("record"),
            RepoError::Backend(msg) => Self::Internal(msg),
        }
    }
}
