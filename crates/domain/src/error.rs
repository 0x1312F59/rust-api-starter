/// Errors a repository implementation may return.
///
/// Backends translate their native errors into these variants, e.g. a unique
/// constraint violation becomes [`RepoError::Conflict`] whether it came from
/// PostgreSQL (`23505`), MySQL (`1062`), SQLite (`2067`) or MongoDB (`11000`).
#[derive(Debug, thiserror::Error)]
pub enum RepoError {
    #[error("record already exists: {0}")]
    Conflict(String),
    #[error("record not found")]
    NotFound,
    #[error("database error: {0}")]
    Backend(String),
}

impl RepoError {
    pub fn backend(err: impl std::fmt::Display) -> Self {
        Self::Backend(err.to_string())
    }
}
