//! Repository ports. Each storage backend implements these traits; the
//! application layer only ever sees `Arc<dyn Trait>`.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    Page, PageRequest, Project, ProjectFilter, RefreshToken, RepoError, Task, TaskFilter, User,
};

pub type RepoResult<T> = Result<T, RepoError>;

/// Connection-level operations, used by readiness checks.
#[async_trait]
pub trait Database: Send + Sync {
    /// Short backend name, e.g. `postgres`, `mysql`, `sqlite`, `mongodb`.
    fn backend(&self) -> &'static str;
    async fn ping(&self) -> RepoResult<()>;
}

#[async_trait]
pub trait UserRepo: Send + Sync {
    /// Fails with [`RepoError::Conflict`] when the email is taken.
    async fn create(&self, user: &User) -> RepoResult<()>;
    async fn find_by_id(&self, id: Uuid) -> RepoResult<Option<User>>;
    async fn find_by_email(&self, email: &str) -> RepoResult<Option<User>>;
    async fn list(&self, page: &PageRequest) -> RepoResult<Page<User>>;
    /// Overwrites the stored row. Fails with [`RepoError::NotFound`].
    async fn update(&self, user: &User) -> RepoResult<()>;
}

#[async_trait]
pub trait TokenRepo: Send + Sync {
    async fn insert(&self, token: &RefreshToken) -> RepoResult<()>;
    async fn find_by_hash(&self, token_hash: &str) -> RepoResult<Option<RefreshToken>>;
    /// Atomically revokes `old_id` and stores `new`.
    ///
    /// Returns `false` (and stores nothing) when `old_id` was already revoked,
    /// which means two clients raced on the same token or a stolen token was
    /// replayed.
    async fn rotate(
        &self,
        old_id: Uuid,
        new: &RefreshToken,
        now: DateTime<Utc>,
    ) -> RepoResult<bool>;
    async fn revoke(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()>;
    async fn revoke_all_for_user(&self, user_id: Uuid, now: DateTime<Utc>) -> RepoResult<()>;
}

#[async_trait]
pub trait ProjectRepo: Send + Sync {
    async fn create(&self, project: &Project) -> RepoResult<()>;
    /// Returns only projects that are not soft-deleted.
    async fn find(&self, id: Uuid) -> RepoResult<Option<Project>>;
    async fn list(
        &self,
        owner_id: Uuid,
        filter: &ProjectFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Project>>;
    async fn update(&self, project: &Project) -> RepoResult<()>;
    /// Soft-deletes the project and all of its tasks in one transaction.
    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()>;
}

#[async_trait]
pub trait TaskRepo: Send + Sync {
    async fn create(&self, task: &Task) -> RepoResult<()>;
    /// Returns only tasks that are not soft-deleted.
    async fn find(&self, id: Uuid) -> RepoResult<Option<Task>>;
    async fn list(
        &self,
        project_id: Uuid,
        filter: &TaskFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Task>>;
    async fn update(&self, task: &Task) -> RepoResult<()>;
    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()>;
}

/// The full set of repositories for one backend.
#[derive(Clone)]
pub struct Repos {
    pub db: Arc<dyn Database>,
    pub users: Arc<dyn UserRepo>,
    pub tokens: Arc<dyn TokenRepo>,
    pub projects: Arc<dyn ProjectRepo>,
    pub tasks: Arc<dyn TaskRepo>,
}

impl Repos {
    /// Builds a [`Repos`] from one value that implements every port.
    pub fn from_single<R>(repo: Arc<R>) -> Self
    where
        R: Database + UserRepo + TokenRepo + ProjectRepo + TaskRepo + 'static,
    {
        Self {
            db: repo.clone(),
            users: repo.clone(),
            tokens: repo.clone(),
            projects: repo.clone(),
            tasks: repo,
        }
    }
}
