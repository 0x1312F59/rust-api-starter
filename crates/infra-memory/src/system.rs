//! Account tokens, jobs and idempotency keys.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::{
    IdempotencyRecord, IdempotencyRepo, Job, JobRepo, JobStatus, OneTimeToken, OneTimeTokenRepo,
    RepoError, TokenPurpose, repo::RepoResult,
};
use uuid::Uuid;

use crate::MemoryStore;

#[async_trait]
impl OneTimeTokenRepo for MemoryStore {
    async fn insert(&self, token: &OneTimeToken) -> RepoResult<()> {
        let mut s = self.write();
        if s.one_time_tokens
            .values()
            .any(|t| t.token_hash == token.token_hash)
        {
            return Err(RepoError::Conflict("one_time_tokens.token_hash".into()));
        }
        s.one_time_tokens.insert(token.id, token.clone());
        Ok(())
    }

    async fn consume(
        &self,
        token_hash: &str,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<Option<OneTimeToken>> {
        let mut s = self.write();
        let token = s.one_time_tokens.values_mut().find(|t| {
            t.token_hash == token_hash
                && t.purpose == purpose
                && t.used_at.is_none()
                && t.expires_at > now
        });
        Ok(token.map(|t| {
            t.used_at = Some(now);
            t.clone()
        }))
    }

    async fn invalidate(
        &self,
        user_id: Uuid,
        purpose: TokenPurpose,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        for t in self.write().one_time_tokens.values_mut() {
            if t.user_id == user_id && t.purpose == purpose {
                t.used_at.get_or_insert(now);
            }
        }
        Ok(())
    }
}

fn runnable(job: &Job, now: DateTime<Utc>) -> bool {
    match job.status {
        JobStatus::Pending => job.run_at <= now,
        JobStatus::Running => job.locked_until.is_some_and(|l| l < now),
        JobStatus::Done | JobStatus::Failed => false,
    }
}

#[async_trait]
impl JobRepo for MemoryStore {
    async fn enqueue(&self, job: &Job) -> RepoResult<()> {
        self.write().jobs.insert(job.id, job.clone());
        Ok(())
    }

    async fn claim(
        &self,
        now: DateTime<Utc>,
        lock_until: DateTime<Utc>,
        limit: u32,
    ) -> RepoResult<Vec<Job>> {
        let mut s = self.write();
        let mut due: Vec<&mut Job> = s.jobs.values_mut().filter(|j| runnable(j, now)).collect();
        due.sort_by_key(|j| j.run_at);
        Ok(due
            .into_iter()
            .take(limit as usize)
            .map(|j| {
                j.status = JobStatus::Running;
                j.locked_until = Some(lock_until);
                j.attempts += 1;
                j.updated_at = now;
                j.clone()
            })
            .collect())
    }

    async fn complete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let mut s = self.write();
        let job = s.jobs.get_mut(&id).ok_or(RepoError::NotFound)?;
        job.status = JobStatus::Done;
        job.locked_until = None;
        job.updated_at = now;
        Ok(())
    }

    async fn reschedule(
        &self,
        id: Uuid,
        error: &str,
        run_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        let mut s = self.write();
        let job = s.jobs.get_mut(&id).ok_or(RepoError::NotFound)?;
        job.status = JobStatus::Pending;
        job.run_at = run_at;
        job.locked_until = None;
        job.last_error = Some(error.to_owned());
        job.updated_at = now;
        Ok(())
    }

    async fn fail(&self, id: Uuid, error: &str, now: DateTime<Utc>) -> RepoResult<()> {
        let mut s = self.write();
        let job = s.jobs.get_mut(&id).ok_or(RepoError::NotFound)?;
        job.status = JobStatus::Failed;
        job.locked_until = None;
        job.last_error = Some(error.to_owned());
        job.updated_at = now;
        Ok(())
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Job>> {
        Ok(self.read().jobs.get(&id).cloned())
    }

    async fn purge_finished(&self, before: DateTime<Utc>) -> RepoResult<u64> {
        let mut s = self.write();
        let n = s.jobs.len();
        s.jobs.retain(|_, j| {
            !(matches!(j.status, JobStatus::Done | JobStatus::Failed) && j.updated_at < before)
        });
        Ok((n - s.jobs.len()) as u64)
    }
}

#[async_trait]
impl IdempotencyRepo for MemoryStore {
    async fn begin(&self, record: &IdempotencyRecord) -> RepoResult<Option<IdempotencyRecord>> {
        let mut s = self.write();
        match s.idempotency.get(&record.key) {
            Some(existing) if existing.expires_at > record.created_at => Ok(Some(existing.clone())),
            _ => {
                s.idempotency.insert(record.key.clone(), record.clone());
                Ok(None)
            }
        }
    }

    async fn complete(
        &self,
        key: &str,
        status: u16,
        content_type: Option<&str>,
        body: &str,
    ) -> RepoResult<()> {
        if let Some(r) = self.write().idempotency.get_mut(key) {
            r.status = Some(status);
            r.content_type = content_type.map(str::to_owned);
            r.body = Some(body.to_owned());
        }
        Ok(())
    }

    async fn release(&self, key: &str) -> RepoResult<()> {
        self.write().idempotency.remove(key);
        Ok(())
    }

    async fn purge_expired(&self, now: DateTime<Utc>) -> RepoResult<u64> {
        let mut s = self.write();
        let n = s.idempotency.len();
        s.idempotency.retain(|_, r| r.expires_at > now);
        Ok((n - s.idempotency.len()) as u64)
    }
}
