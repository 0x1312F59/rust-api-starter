//! Account tokens, the job queue and idempotency keys.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::{
    IdempotencyRecord, IdempotencyRepo, Job, JobRepo, JobStatus, OneTimeToken, OneTimeTokenRepo,
    RepoError, TokenPurpose, repo::RepoResult,
};
use mongodb::{
    Collection, IndexModel,
    bson::{Bson, doc},
    options::{IndexOptions, ReturnDocument},
};
use uuid::Uuid;

use crate::{
    IdempotencyDoc, JobDoc, MongoStore, OneTimeTokenDoc,
    docs::{bdt, buuid},
    map_err,
};

impl MongoStore {
    fn one_time_tokens(&self) -> Collection<OneTimeTokenDoc> {
        self.db.collection("one_time_tokens")
    }
    fn jobs(&self) -> Collection<JobDoc> {
        self.db.collection("jobs")
    }
    fn idempotency(&self) -> Collection<IdempotencyDoc> {
        self.db.collection("idempotency_keys")
    }

    pub(crate) async fn system_indexes(&self) -> RepoResult<()> {
        let unique = IndexOptions::builder().unique(true).build();
        self.one_time_tokens()
            .create_indexes([
                IndexModel::builder()
                    .keys(doc! { "token_hash": 1 })
                    .options(unique)
                    .build(),
                IndexModel::builder().keys(doc! { "user_id": 1 }).build(),
            ])
            .await
            .map_err(map_err)?;
        self.jobs()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "status": 1, "run_at": 1 })
                    .build(),
            )
            .await
            .map_err(map_err)?;
        self.idempotency()
            .create_index(IndexModel::builder().keys(doc! { "expires_at": 1 }).build())
            .await
            .map_err(map_err)?;
        Ok(())
    }
}

#[async_trait]
impl OneTimeTokenRepo for MongoStore {
    async fn insert(&self, token: &OneTimeToken) -> RepoResult<()> {
        self.one_time_tokens()
            .insert_one(OneTimeTokenDoc::from(token))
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
        // find_one_and_update is atomic per document.
        self.one_time_tokens()
            .find_one_and_update(
                doc! {
                    "token_hash": token_hash,
                    "purpose": purpose.as_str(),
                    "used_at": null,
                    "expires_at": { "$gt": bdt(now) },
                },
                doc! { "$set": { "used_at": bdt(now) } },
            )
            .return_document(ReturnDocument::After)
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
        self.one_time_tokens()
            .update_many(
                doc! { "user_id": buuid(user_id), "purpose": purpose.as_str(), "used_at": null },
                doc! { "$set": { "used_at": bdt(now) } },
            )
            .await
            .map(|_| ())
            .map_err(map_err)
    }
}

fn runnable(now: DateTime<Utc>) -> mongodb::bson::Document {
    doc! {
        "$or": [
            { "status": JobStatus::Pending.as_str(), "run_at": { "$lte": bdt(now) } },
            { "status": JobStatus::Running.as_str(), "locked_until": { "$lt": bdt(now) } },
        ]
    }
}

#[async_trait]
impl JobRepo for MongoStore {
    async fn enqueue(&self, job: &Job) -> RepoResult<()> {
        self.jobs()
            .insert_one(JobDoc::from(job))
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    /// Each claim is one atomic `findOneAndUpdate`, so concurrent workers
    /// never receive the same job.
    async fn claim(
        &self,
        now: DateTime<Utc>,
        lock_until: DateTime<Utc>,
        limit: u32,
    ) -> RepoResult<Vec<Job>> {
        let mut claimed = Vec::new();
        for _ in 0..limit {
            let job = self
                .jobs()
                .find_one_and_update(
                    runnable(now),
                    doc! {
                        "$set": {
                            "status": JobStatus::Running.as_str(),
                            "locked_until": bdt(lock_until),
                            "updated_at": bdt(now),
                        },
                        "$inc": { "attempts": 1_i64 },
                    },
                )
                .sort(doc! { "run_at": 1 })
                .return_document(ReturnDocument::After)
                .await
                .map_err(map_err)?;
            match job {
                Some(doc) => claimed.push(Job::try_from(doc)?),
                None => break,
            }
        }
        Ok(claimed)
    }

    async fn complete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        self.set_job(
            id,
            doc! {
                "status": JobStatus::Done.as_str(),
                "locked_until": Bson::Null,
                "updated_at": bdt(now),
            },
        )
        .await
    }

    async fn reschedule(
        &self,
        id: Uuid,
        error: &str,
        run_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        self.set_job(
            id,
            doc! {
                "status": JobStatus::Pending.as_str(),
                "run_at": bdt(run_at),
                "locked_until": Bson::Null,
                "last_error": error,
                "updated_at": bdt(now),
            },
        )
        .await
    }

    async fn fail(&self, id: Uuid, error: &str, now: DateTime<Utc>) -> RepoResult<()> {
        self.set_job(
            id,
            doc! {
                "status": JobStatus::Failed.as_str(),
                "locked_until": Bson::Null,
                "last_error": error,
                "updated_at": bdt(now),
            },
        )
        .await
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Job>> {
        self.jobs()
            .find_one(doc! { "_id": buuid(id) })
            .await
            .map_err(map_err)?
            .map(Job::try_from)
            .transpose()
    }

    async fn purge_finished(&self, before: DateTime<Utc>) -> RepoResult<u64> {
        self.jobs()
            .delete_many(doc! {
                "status": { "$in": [JobStatus::Done.as_str(), JobStatus::Failed.as_str()] },
                "updated_at": { "$lt": bdt(before) },
            })
            .await
            .map(|r| r.deleted_count)
            .map_err(map_err)
    }
}

impl MongoStore {
    async fn set_job(&self, id: Uuid, set: mongodb::bson::Document) -> RepoResult<()> {
        self.jobs()
            .update_one(doc! { "_id": buuid(id) }, doc! { "$set": set })
            .await
            .map(|_| ())
            .map_err(map_err)
    }
}

#[async_trait]
impl IdempotencyRepo for MongoStore {
    async fn begin(&self, record: &IdempotencyRecord) -> RepoResult<Option<IdempotencyRecord>> {
        for _ in 0..2 {
            match self
                .idempotency()
                .insert_one(IdempotencyDoc::from(record))
                .await
                .map_err(map_err)
            {
                Ok(_) => return Ok(None),
                Err(RepoError::Conflict(_)) => {}
                Err(e) => return Err(e),
            }
            let existing = self
                .idempotency()
                .find_one(doc! { "_id": &record.key })
                .await
                .map_err(map_err)?
                .map(IdempotencyRecord::try_from)
                .transpose()?;
            match existing {
                Some(e) if e.expires_at > record.created_at => return Ok(Some(e)),
                _ => {
                    self.idempotency()
                        .delete_one(doc! {
                            "_id": &record.key,
                            "expires_at": { "$lte": bdt(record.created_at) },
                        })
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
        self.idempotency()
            .update_one(
                doc! { "_id": key },
                doc! { "$set": {
                    "status": i32::from(status),
                    "content_type": content_type,
                    "body": body,
                } },
            )
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn release(&self, key: &str) -> RepoResult<()> {
        self.idempotency()
            .delete_one(doc! { "_id": key })
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn purge_expired(&self, now: DateTime<Utc>) -> RepoResult<u64> {
        self.idempotency()
            .delete_many(doc! { "expires_at": { "$lte": bdt(now) } })
            .await
            .map(|r| r.deleted_count)
            .map_err(map_err)
    }
}
