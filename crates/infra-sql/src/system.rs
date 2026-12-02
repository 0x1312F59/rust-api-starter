//! Account tokens, the job queue and idempotency keys.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::{
    IdempotencyRecord, IdempotencyRepo, Job, JobRepo, JobStatus, OneTimeToken, OneTimeTokenRepo,
    RepoError, TokenPurpose, repo::RepoResult,
};
use sea_orm::{
    ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{Expr, ExprTrait},
};
use uuid::Uuid;

use crate::{
    SqlStore,
    convert::{idempotency_active, job_active, one_time_token_active},
    entities::{idempotency_keys, jobs, one_time_tokens},
    map_err,
};

#[async_trait]
impl OneTimeTokenRepo for SqlStore {
    async fn insert(&self, token: &OneTimeToken) -> RepoResult<()> {
        one_time_tokens::Entity::insert(one_time_token_active(token))
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn consume(
        &self,
        token_hash: &str,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<Option<OneTimeToken>> {
        use one_time_tokens::Column as C;
        // The conditional update is the atomic step: of two concurrent
        // consumers only one sees an affected row.
        let res = one_time_tokens::Entity::update_many()
            .col_expr(C::UsedAt, Expr::value(now))
            .filter(C::TokenHash.eq(token_hash))
            .filter(C::Purpose.eq(purpose.as_str()))
            .filter(C::UsedAt.is_null())
            .filter(C::ExpiresAt.gt(now))
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 {
            return Ok(None);
        }
        one_time_tokens::Entity::find()
            .filter(C::TokenHash.eq(token_hash))
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(OneTimeToken::try_from)
            .transpose()
    }

    async fn invalidate(
        &self,
        user_id: Uuid,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        use one_time_tokens::Column as C;
        one_time_tokens::Entity::update_many()
            .col_expr(C::UsedAt, Expr::value(now))
            .filter(C::UserId.eq(user_id))
            .filter(C::Purpose.eq(purpose.as_str()))
            .filter(C::UsedAt.is_null())
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }
}

/// Pending and due, or running with an expired lock.
fn runnable(now: DateTime<Utc>) -> Condition {
    use jobs::Column as C;
    Condition::any()
        .add(
            Condition::all()
                .add(C::Status.eq(JobStatus::Pending.as_str()))
                .add(C::RunAt.lte(now)),
        )
        .add(
            Condition::all()
                .add(C::Status.eq(JobStatus::Running.as_str()))
                .add(C::LockedUntil.lt(now)),
        )
}

#[async_trait]
impl JobRepo for SqlStore {
    async fn enqueue(&self, job: &Job) -> RepoResult<()> {
        jobs::Entity::insert(job_active(job)?)
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    /// Portable claim without `SELECT ... FOR UPDATE SKIP LOCKED` (which
    /// SQLite lacks): read candidates, then claim each with an update that
    /// re-checks the runnable condition. Only the worker whose update affects
    /// the row owns the job.
    async fn claim(
        &self,
        now: DateTime<Utc>,
        lock_until: DateTime<Utc>,
        limit: u32,
    ) -> RepoResult<Vec<Job>> {
        use jobs::Column as C;
        let candidates = jobs::Entity::find()
            .filter(runnable(now))
            .order_by_asc(C::RunAt)
            .limit(u64::from(limit) * 2)
            .all(&self.db)
            .await
            .map_err(map_err)?;

        let mut claimed = Vec::new();
        for candidate in candidates {
            if claimed.len() >= limit as usize {
                break;
            }
            let res = jobs::Entity::update_many()
                .col_expr(C::Status, Expr::value(JobStatus::Running.as_str()))
                .col_expr(C::LockedUntil, Expr::value(lock_until))
                .col_expr(C::Attempts, Expr::col(C::Attempts).add(1))
                .col_expr(C::UpdatedAt, Expr::value(now))
                .filter(C::Id.eq(candidate.id))
                .filter(runnable(now))
                .exec(&self.db)
                .await
                .map_err(map_err)?;
            if res.rows_affected == 1 {
                let mut job = Job::try_from(candidate)?;
                job.status = JobStatus::Running;
                job.locked_until = Some(lock_until);
                job.attempts += 1;
                job.updated_at = now;
                claimed.push(job);
            }
        }
        Ok(claimed)
    }

    async fn complete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        use jobs::Column as C;
        jobs::Entity::update_many()
            .col_expr(C::Status, Expr::value(JobStatus::Done.as_str()))
            .col_expr(C::LockedUntil, Expr::value(Option::<DateTime<Utc>>::None))
            .col_expr(C::UpdatedAt, Expr::value(now))
            .filter(C::Id.eq(id))
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn reschedule(
        &self,
        id: Uuid,
        error: &str,
        run_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        use jobs::Column as C;
        jobs::Entity::update_many()
            .col_expr(C::Status, Expr::value(JobStatus::Pending.as_str()))
            .col_expr(C::RunAt, Expr::value(run_at))
            .col_expr(C::LockedUntil, Expr::value(Option::<DateTime<Utc>>::None))
            .col_expr(C::LastError, Expr::value(error))
            .col_expr(C::UpdatedAt, Expr::value(now))
            .filter(C::Id.eq(id))
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn fail(&self, id: Uuid, error: &str, now: DateTime<Utc>) -> RepoResult<()> {
        use jobs::Column as C;
        jobs::Entity::update_many()
            .col_expr(C::Status, Expr::value(JobStatus::Failed.as_str()))
            .col_expr(C::LockedUntil, Expr::value(Option::<DateTime<Utc>>::None))
            .col_expr(C::LastError, Expr::value(error))
            .col_expr(C::UpdatedAt, Expr::value(now))
            .filter(C::Id.eq(id))
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Job>> {
        jobs::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(Job::try_from)
            .transpose()
    }

    async fn purge_finished(&self, before: DateTime<Utc>) -> RepoResult<u64> {
        use jobs::Column as C;
        jobs::Entity::delete_many()
            .filter(C::Status.is_in([JobStatus::Done.as_str(), JobStatus::Failed.as_str()]))
            .filter(C::UpdatedAt.lt(before))
            .exec(&self.db)
            .await
            .map(|r| r.rows_affected)
            .map_err(map_err)
    }
}

#[async_trait]
impl IdempotencyRepo for SqlStore {
    async fn begin(&self, record: &IdempotencyRecord) -> RepoResult<Option<IdempotencyRecord>> {
        use idempotency_keys::Column as C;
        // Two rounds at most: the second runs after deleting an expired row.
        for _ in 0..2 {
            let inserted = idempotency_keys::Entity::insert(idempotency_active(record))
                .exec_without_returning(&self.db)
                .await
                .map_err(map_err);
            match inserted {
                Ok(_) => return Ok(None),
                Err(RepoError::Conflict(_)) => {}
                Err(e) => return Err(e),
            }
            let existing = idempotency_keys::Entity::find_by_id(record.key.clone())
                .one(&self.db)
                .await
                .map_err(map_err)?
                .map(IdempotencyRecord::try_from)
                .transpose()?;
            match existing {
                Some(e) if e.expires_at > record.created_at => return Ok(Some(e)),
                // Expired (or deleted meanwhile): clear it and try again.
                _ => {
                    idempotency_keys::Entity::delete_many()
                        .filter(C::Id.eq(record.key.clone()))
                        .filter(C::ExpiresAt.lte(record.created_at))
                        .exec(&self.db)
                        .await
                        .map_err(map_err)?;
                }
            }
        }
        Err(RepoError::Conflict("idempotency key is busy".into()))
    }

    async fn complete(
        &self,
        key: &str,
        status: u16,
        content_type: Option<&str>,
        body: &str,
    ) -> RepoResult<()> {
        use idempotency_keys::Column as C;
        idempotency_keys::Entity::update_many()
            .col_expr(C::Status, Expr::value(i32::from(status)))
            .col_expr(C::ContentType, Expr::value(content_type.map(str::to_owned)))
            .col_expr(C::Body, Expr::value(body))
            .filter(C::Id.eq(key))
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn release(&self, key: &str) -> RepoResult<()> {
        idempotency_keys::Entity::delete_by_id(key.to_owned())
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn purge_expired(&self, now: DateTime<Utc>) -> RepoResult<u64> {
        idempotency_keys::Entity::delete_many()
            .filter(idempotency_keys::Column::ExpiresAt.lte(now))
            .exec(&self.db)
            .await
            .map(|r| r.rows_affected)
            .map_err(map_err)
    }
}
