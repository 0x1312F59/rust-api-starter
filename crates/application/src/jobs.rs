//! A small, portable background job queue stored in the application database.
//!
//! * [`JobQueue`] enqueues work from services.
//! * [`JobRunner`] claims due jobs, runs the registered [`JobHandler`] for
//!   each and retries failures with exponential backoff.
//!
//! Claiming is atomic on every backend, so several workers (or API replicas
//! running the embedded worker) can share one queue. A job whose worker died
//! is taken over once its lock expires, which makes delivery *at least once*:
//! handlers should be idempotent.

use std::{collections::HashMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use domain::{Job, JobStatus, Repos, new_id, time};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    ServiceError, ServiceResult,
    mail::{EmailMessage, Mailer},
};

/// Job kind for [`EmailMessage`] payloads.
pub const EMAIL_SEND: &str = "email.send";

pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;

/// Enqueues jobs. Cheap to clone.
#[derive(Clone)]
pub struct JobQueue {
    repos: Repos,
}

impl JobQueue {
    pub fn new(repos: Repos) -> Self {
        Self { repos }
    }

    /// Enqueues `payload` (serialized as JSON) for the handler of `kind`.
    pub async fn enqueue<T: Serialize + Sync>(
        &self,
        kind: &str,
        payload: &T,
    ) -> ServiceResult<Uuid> {
        let payload = serde_json::to_string(payload)
            .map_err(|e| ServiceError::Internal(format!("job payload: {e}")))?;
        let now = time::now();
        let job = Job {
            id: new_id(),
            kind: kind.to_owned(),
            payload,
            status: JobStatus::Pending,
            attempts: 0,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            run_at: now,
            locked_until: None,
            last_error: None,
            created_at: now,
            updated_at: now,
        };
        self.repos.jobs.enqueue(&job).await?;
        Ok(job.id)
    }

    pub async fn send_email(&self, message: &EmailMessage) -> ServiceResult<Uuid> {
        self.enqueue(EMAIL_SEND, message).await
    }
}

/// Runs one kind of job. Return `Err` to have the job retried.
#[async_trait]
pub trait JobHandler: Send + Sync {
    async fn handle(&self, payload: &str) -> Result<(), String>;
}

/// Sends queued [`EmailMessage`]s through a [`Mailer`].
pub struct SendEmail(pub Arc<dyn Mailer>);

#[async_trait]
impl JobHandler for SendEmail {
    async fn handle(&self, payload: &str) -> Result<(), String> {
        let message: EmailMessage =
            serde_json::from_str(payload).map_err(|e| format!("bad payload: {e}"))?;
        self.0.send(&message).await
    }
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Sleep between polls when the queue is empty.
    pub poll_interval: Duration,
    /// Jobs claimed per poll.
    pub batch_size: u32,
    /// How long a claim lasts before another worker may take the job over.
    /// Must be longer than any handler runs.
    pub lock_for: TimeDelta,
    /// Finished jobs and expired idempotency keys older than this are purged.
    pub retention: TimeDelta,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            batch_size: 10,
            lock_for: TimeDelta::minutes(5),
            retention: TimeDelta::days(7),
        }
    }
}

/// Delay before retry number `attempt` (1-based): 5 s, 10 s, 20 s, ...
/// capped at one hour.
pub fn backoff(attempt: u32) -> TimeDelta {
    let exp = attempt.saturating_sub(1).min(20);
    TimeDelta::seconds((5_i64 << exp).min(3600))
}

#[derive(Clone)]
pub struct JobRunner {
    repos: Repos,
    handlers: Arc<HashMap<String, Arc<dyn JobHandler>>>,
    cfg: WorkerConfig,
}

impl JobRunner {
    pub fn new(repos: Repos, cfg: WorkerConfig) -> Self {
        Self {
            repos,
            handlers: Arc::new(HashMap::new()),
            cfg,
        }
    }

    /// Registers the handler for `kind`, replacing any previous one.
    #[must_use]
    pub fn handler(mut self, kind: &str, handler: impl JobHandler + 'static) -> Self {
        Arc::make_mut(&mut self.handlers).insert(kind.to_owned(), Arc::new(handler));
        self
    }

    /// The standard set of handlers: email delivery.
    pub fn with_defaults(repos: Repos, cfg: WorkerConfig, mailer: Arc<dyn Mailer>) -> Self {
        Self::new(repos, cfg).handler(EMAIL_SEND, SendEmail(mailer))
    }

    /// Claims and runs one batch. Returns the number of jobs processed.
    pub async fn run_once(&self) -> ServiceResult<usize> {
        let now = time::now();
        let jobs = self
            .repos
            .jobs
            .claim(now, now + self.cfg.lock_for, self.cfg.batch_size)
            .await?;
        let n = jobs.len();
        for job in jobs {
            self.execute(job).await?;
        }
        Ok(n)
    }

    async fn execute(&self, job: Job) -> ServiceResult<()> {
        let started = std::time::Instant::now();
        let result = match self.handlers.get(&job.kind) {
            Some(h) => h.handle(&job.payload).await,
            None => {
                // No point retrying: nothing will handle it.
                let msg = format!("no handler for job kind `{}`", job.kind);
                tracing::error!(job_id = %job.id, "{msg}");
                self.repos.jobs.fail(job.id, &msg, time::now()).await?;
                return Ok(());
            }
        };
        let now = time::now();
        let elapsed_ms = started.elapsed().as_millis();
        match result {
            Ok(()) => {
                tracing::info!(job_id = %job.id, kind = %job.kind, elapsed_ms, "job done");
                metrics::counter!("jobs_processed_total", "kind" => job.kind.clone(), "outcome" => "done")
                    .increment(1);
                self.repos.jobs.complete(job.id, now).await?;
            }
            Err(e) if job.attempts >= job.max_attempts => {
                tracing::error!(job_id = %job.id, kind = %job.kind, attempts = job.attempts, error = %e, "job failed for good");
                metrics::counter!("jobs_processed_total", "kind" => job.kind.clone(), "outcome" => "failed")
                    .increment(1);
                self.repos.jobs.fail(job.id, &e, now).await?;
            }
            Err(e) => {
                let run_at: DateTime<Utc> = now + backoff(job.attempts);
                tracing::warn!(job_id = %job.id, kind = %job.kind, attempts = job.attempts, error = %e, %run_at, "job failed, will retry");
                metrics::counter!("jobs_processed_total", "kind" => job.kind.clone(), "outcome" => "retry")
                    .increment(1);
                self.repos.jobs.reschedule(job.id, &e, run_at, now).await?;
            }
        }
        Ok(())
    }

    /// Deletes finished jobs and expired idempotency keys.
    pub async fn purge(&self) -> ServiceResult<()> {
        let now = time::now();
        let jobs = self
            .repos
            .jobs
            .purge_finished(now - self.cfg.retention)
            .await?;
        let keys = self.repos.idempotency.purge_expired(now).await?;
        if jobs + keys > 0 {
            tracing::info!(jobs, idempotency_keys = keys, "purged old records");
        }
        Ok(())
    }

    /// Polls until `shutdown` resolves. Errors are logged and the loop
    /// continues, so a database hiccup does not kill the worker.
    pub async fn run(&self, shutdown: impl std::future::Future<Output = ()>) {
        tokio::pin!(shutdown);
        let mut last_purge = std::time::Instant::now();
        tracing::info!(handlers = ?self.handlers.keys().collect::<Vec<_>>(), "job worker started");
        loop {
            let processed = match self.run_once().await {
                Ok(n) => n,
                Err(e) => {
                    tracing::error!(error = %e, "job worker poll failed");
                    0
                }
            };
            if last_purge.elapsed() > Duration::from_secs(3600) {
                last_purge = std::time::Instant::now();
                if let Err(e) = self.purge().await {
                    tracing::error!(error = %e, "purge failed");
                }
            }
            // A full batch means more may be waiting: poll again at once.
            if processed as u32 >= self.cfg.batch_size {
                continue;
            }
            tokio::select! {
                () = &mut shutdown => break,
                () = tokio::time::sleep(self.cfg.poll_interval) => {}
            }
        }
        tracing::info!("job worker stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use infra_memory::MemoryStore;

    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), TimeDelta::seconds(5));
        assert_eq!(backoff(2), TimeDelta::seconds(10));
        assert_eq!(backoff(4), TimeDelta::seconds(40));
        assert_eq!(backoff(30), TimeDelta::hours(1));
    }

    struct Flaky {
        fail_times: Mutex<u32>,
        seen: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl JobHandler for Arc<Flaky> {
        async fn handle(&self, payload: &str) -> Result<(), String> {
            self.seen.lock().unwrap().push(payload.to_owned());
            let mut left = self.fail_times.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                return Err("boom".into());
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn retries_then_completes() {
        let repos = MemoryStore::repos();
        let flaky = Arc::new(Flaky {
            fail_times: Mutex::new(1),
            seen: Mutex::new(vec![]),
        });
        let runner =
            JobRunner::new(repos.clone(), WorkerConfig::default()).handler("t", flaky.clone());
        let id = JobQueue::new(repos.clone())
            .enqueue("t", &"x")
            .await
            .unwrap();

        assert_eq!(runner.run_once().await.unwrap(), 1);
        let job = repos.jobs.find(id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Pending);
        assert_eq!(job.last_error.as_deref(), Some("boom"));
        assert!(job.run_at > job.updated_at, "retry is delayed");
        // Not due yet.
        assert_eq!(runner.run_once().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts_and_fails_unknown_kinds() {
        let repos = MemoryStore::repos();
        let flaky = Arc::new(Flaky {
            fail_times: Mutex::new(u32::MAX),
            seen: Mutex::new(vec![]),
        });
        let runner = JobRunner::new(repos.clone(), WorkerConfig::default()).handler("t", flaky);
        let q = JobQueue::new(repos.clone());
        let id = q.enqueue("t", &1).await.unwrap();
        // Make the last attempt due immediately.
        let mut job = repos.jobs.find(id).await.unwrap().unwrap();
        job.attempts = DEFAULT_MAX_ATTEMPTS - 1;
        repos.jobs.enqueue(&job).await.unwrap();
        runner.run_once().await.unwrap();
        assert_eq!(
            repos.jobs.find(id).await.unwrap().unwrap().status,
            JobStatus::Failed
        );

        let other = q.enqueue("nope", &1).await.unwrap();
        runner.run_once().await.unwrap();
        let job = repos.jobs.find(other).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Failed);
        assert_eq!(job.attempts, 1);
    }
}
