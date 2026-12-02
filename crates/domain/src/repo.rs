//! Repository ports. Each storage backend implements these traits; the
//! application layer only ever sees `Arc<dyn Trait>`.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    IdempotencyRecord, Job, OneTimeToken, Page, PageRequest, Project, ProjectFilter, RefreshToken,
    RepoError, Task, TaskFilter, TokenPurpose, User,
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
    /// Revokes every active token of the user, except those of
    /// `except_session` when given.
    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_session: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> RepoResult<()>;
    /// Unrevoked, unexpired tokens of the user: one per live session.
    async fn list_active_for_user(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<Vec<RefreshToken>>;
    /// Revokes the session's active token. Returns `false` when the user has
    /// no active session with that id.
    async fn revoke_session(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<bool>;
}

#[async_trait]
pub trait OneTimeTokenRepo: Send + Sync {
    async fn insert(&self, token: &OneTimeToken) -> RepoResult<()>;
    /// Atomically marks an unused, unexpired token as used and returns it.
    /// `None` when the token is unknown, used, expired or of another purpose.
    async fn consume(
        &self,
        token_hash: &str,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<Option<OneTimeToken>>;
    /// Marks all unused tokens of this purpose for the user as used.
    async fn invalidate(
        &self,
        user_id: Uuid,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<()>;
}

#[async_trait]
pub trait JobRepo: Send + Sync {
    async fn enqueue(&self, job: &Job) -> RepoResult<()>;
    /// Claims up to `limit` runnable jobs: pending ones whose `run_at` has
    /// passed, and running ones whose lock expired. Each claimed job is set
    /// to `running`, locked until `lock_until`, and its `attempts` is
    /// incremented. A job is never handed to two concurrent callers.
    async fn claim(
        &self,
        now: DateTime<Utc>,
        lock_until: DateTime<Utc>,
        limit: u32,
    ) -> RepoResult<Vec<Job>>;
    async fn complete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()>;
    /// Puts the job back to `pending`, runnable from `run_at`.
    async fn reschedule(
        &self,
        id: Uuid,
        error: &str,
        run_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> RepoResult<()>;
    /// Gives up on the job for good.
    async fn fail(&self, id: Uuid, error: &str, now: DateTime<Utc>) -> RepoResult<()>;
    async fn find(&self, id: Uuid) -> RepoResult<Option<Job>>;
    /// Deletes `done`/`failed` jobs last updated before `before`.
    async fn purge_finished(&self, before: DateTime<Utc>) -> RepoResult<u64>;
}

#[async_trait]
pub trait IdempotencyRepo: Send + Sync {
    /// Stores `record` if its key is new (or the old one expired) and returns
    /// `None`; otherwise returns the existing record untouched.
    async fn begin(&self, record: &IdempotencyRecord) -> RepoResult<Option<IdempotencyRecord>>;
    async fn complete(
        &self,
        key: &str,
        status: u16,
        content_type: Option<&str>,
        body: &str,
    ) -> RepoResult<()>;
    /// Forgets an in-progress key so the client may retry (after a 5xx).
    async fn release(&self, key: &str) -> RepoResult<()>;
    async fn purge_expired(&self, now: DateTime<Utc>) -> RepoResult<u64>;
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
    pub one_time_tokens: Arc<dyn OneTimeTokenRepo>,
    pub jobs: Arc<dyn JobRepo>,
    pub idempotency: Arc<dyn IdempotencyRepo>,
    // xtask:repos-fields
}

impl Repos {
    /// Builds a [`Repos`] from one value that implements every port.
    pub fn from_single<R: AllRepos + 'static>(repo: Arc<R>) -> Self {
        Self {
            db: repo.clone(),
            users: repo.clone(),
            tokens: repo.clone(),
            projects: repo.clone(),
            tasks: repo.clone(),
            one_time_tokens: repo.clone(),
            jobs: repo.clone(),
            idempotency: repo.clone(),
            // xtask:repos-init
        }
    }
}

/// Every repository port. A backend implements all of them on one type and
/// passes it to [`Repos::from_single`].
pub trait AllRepos:
    Database
    + UserRepo
    + TokenRepo
    + ProjectRepo
    + TaskRepo
    + OneTimeTokenRepo
    + JobRepo
    + IdempotencyRepo // xtask:all-repos
{
}

impl<T> AllRepos for T where
    T: Database
        + UserRepo
        + TokenRepo
        + ProjectRepo
        + TaskRepo
        + OneTimeTokenRepo
        + JobRepo
        + IdempotencyRepo // xtask:all-repos-impl
{
}
