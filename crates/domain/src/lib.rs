//! Domain layer: entities, value types and the repository *ports* that every
//! storage backend (SQL, MongoDB, in-memory) implements.
//!
//! This crate deliberately knows nothing about HTTP or any database driver,
//! so business rules can be unit-tested without I/O.

pub mod error;
pub mod model;
pub mod page;
pub mod repo;
pub mod time;

pub use error::RepoError;
pub use model::*;
pub use page::{Page, PageRequest, SortDir};
pub use repo::{
    AllRepos, Database, IdempotencyRepo, JobRepo, OneTimeTokenRepo, ProjectRepo, Repos, TaskRepo,
    TokenRepo, UserRepo,
};
// xtask:domain-modules
