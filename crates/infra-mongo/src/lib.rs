//! MongoDB backend (`DATABASE_URL=mongodb://...`).
//!
//! Ids are stored as BSON UUIDs (binary subtype 4). UUID v7 bytes sort by
//! creation time, so `_id` is the keyset-pagination key here too, like the SQL
//! backends. Multi-document writes (token rotation, project delete) use
//! transactions, which MongoDB only supports on a replica set or sharded
//! cluster. The bundled docker-compose runs a single-node replica set.

mod docs;
mod system;
// xtask:mongo-modules

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
pub(crate) use docs::{IdempotencyDoc, JobDoc, OneTimeTokenDoc};
use docs::{ProjectDoc, TaskDoc, TokenDoc, UserDoc, bdt, buuid};
use domain::{
    Database, Page, PageRequest, Project, ProjectFilter, ProjectRepo, RefreshToken, RepoError,
    Repos, SortDir, Task, TaskFilter, TaskRepo, TokenRepo, User, UserRepo, repo::RepoResult,
};
use futures_util::TryStreamExt;
use mongodb::{
    Client, Collection, IndexModel,
    bson::{Document, doc},
    error::{ErrorKind, WriteFailure},
    options::{ClientOptions, IndexOptions},
};
use uuid::Uuid;

const DEFAULT_DB: &str = "app";

#[derive(Clone)]
pub struct MongoStore {
    client: Client,
    db: mongodb::Database,
}

impl MongoStore {
    /// Connects and verifies the server is reachable. The database name comes
    /// from the URL path (`mongodb://host/mydb`), defaulting to `app`.
    pub async fn connect(url: &str, max_pool_size: u32) -> RepoResult<Self> {
        let mut options = ClientOptions::parse(url).await.map_err(map_err)?;
        options
            .app_name
            .get_or_insert_with(|| "rust-api-starter".into());
        options.max_pool_size = Some(max_pool_size);
        options.server_selection_timeout = Some(Duration::from_secs(5));
        options.connect_timeout = Some(Duration::from_secs(5));
        let db_name = options
            .default_database
            .clone()
            .unwrap_or_else(|| DEFAULT_DB.into());
        let client = Client::with_options(options).map_err(map_err)?;
        let store = Self {
            db: client.database(&db_name),
            client,
        };
        store.ping().await?;
        Ok(store)
    }

    /// The MongoDB equivalent of migrations: create collections' indexes.
    /// Idempotent.
    pub async fn ensure_indexes(&self) -> RepoResult<()> {
        let unique = || IndexOptions::builder().unique(true).build();
        self.users()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "email": 1 })
                    .options(unique())
                    .build(),
            )
            .await
            .map_err(map_err)?;
        self.tokens()
            .create_indexes([
                IndexModel::builder()
                    .keys(doc! { "token_hash": 1 })
                    .options(unique())
                    .build(),
                IndexModel::builder().keys(doc! { "user_id": 1 }).build(),
            ])
            .await
            .map_err(map_err)?;
        self.projects()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "owner_id": 1, "_id": 1 })
                    .build(),
            )
            .await
            .map_err(map_err)?;
        self.tasks()
            .create_index(
                IndexModel::builder()
                    .keys(doc! { "project_id": 1, "_id": 1 })
                    .build(),
            )
            .await
            .map_err(map_err)?;
        self.system_indexes().await?;
        // xtask:mongo-indexes
        Ok(())
    }

    /// Drops the database and recreates the indexes.
    pub async fn reset(&self) -> RepoResult<()> {
        self.db.drop().await.map_err(map_err)?;
        self.ensure_indexes().await
    }

    pub fn into_repos(self) -> Repos {
        Repos::from_single(Arc::new(self))
    }

    fn users(&self) -> Collection<UserDoc> {
        self.db.collection("users")
    }
    fn tokens(&self) -> Collection<TokenDoc> {
        self.db.collection("refresh_tokens")
    }
    fn projects(&self) -> Collection<ProjectDoc> {
        self.db.collection("projects")
    }
    fn tasks(&self) -> Collection<TaskDoc> {
        self.db.collection("tasks")
    }
    // xtask:mongo-collections
}

/// Maps driver errors; duplicate key (11000) becomes a conflict.
fn map_err(err: mongodb::error::Error) -> RepoError {
    if let ErrorKind::Write(WriteFailure::WriteError(we)) = err.kind.as_ref()
        && we.code == 11000
    {
        return RepoError::Conflict(we.message.clone());
    }
    RepoError::Backend(err.to_string())
}

/// Escapes regex metacharacters so user input is matched literally.
fn regex_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if "\\^$.|?*+()[]{}".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Adds the keyset condition to `filter` and returns the sort document.
fn keyset(filter: &mut Document, page: &PageRequest) -> Document {
    let (op, dir) = match page.dir {
        SortDir::Asc => ("$gt", 1),
        SortDir::Desc => ("$lt", -1),
    };
    if let Some(after) = page.after {
        filter.insert("_id", doc! { op: buuid(after) });
    }
    doc! { "_id": dir }
}

async fn find_page<D, T>(
    coll: &Collection<D>,
    mut filter: Document,
    page: &PageRequest,
    id: impl Fn(&T) -> Uuid,
) -> RepoResult<Page<T>>
where
    D: serde::de::DeserializeOwned + Send + Sync,
    T: TryFrom<D, Error = RepoError>,
{
    let sort = keyset(&mut filter, page);
    let docs: Vec<D> = coll
        .find(filter)
        .sort(sort)
        .limit(i64::try_from(page.fetch_limit()).unwrap_or(i64::MAX))
        .await
        .map_err(map_err)?
        .try_collect()
        .await
        .map_err(map_err)?;
    let rows = docs
        .into_iter()
        .map(T::try_from)
        .collect::<RepoResult<Vec<T>>>()?;
    Ok(Page::from_overfetch(rows, page, id))
}

#[async_trait]
impl Database for MongoStore {
    fn backend(&self) -> &'static str {
        "mongodb"
    }

    async fn ping(&self) -> RepoResult<()> {
        self.db
            .run_command(doc! { "ping": 1 })
            .await
            .map(|_| ())
            .map_err(map_err)
    }
}

#[async_trait]
impl UserRepo for MongoStore {
    async fn create(&self, user: &User) -> RepoResult<()> {
        self.users()
            .insert_one(UserDoc::from(user))
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find_by_id(&self, id: Uuid) -> RepoResult<Option<User>> {
        self.users()
            .find_one(doc! { "_id": buuid(id) })
            .await
            .map_err(map_err)?
            .map(User::try_from)
            .transpose()
    }

    async fn find_by_email(&self, email: &str) -> RepoResult<Option<User>> {
        self.users()
            .find_one(doc! { "email": email })
            .await
            .map_err(map_err)?
            .map(User::try_from)
            .transpose()
    }

    async fn list(&self, page: &PageRequest) -> RepoResult<Page<User>> {
        find_page(&self.users(), doc! {}, page, |u: &User| u.id).await
    }

    async fn update(&self, user: &User) -> RepoResult<()> {
        let res = self
            .users()
            .replace_one(doc! { "_id": buuid(user.id) }, UserDoc::from(user))
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }
}

#[async_trait]
impl TokenRepo for MongoStore {
    async fn insert(&self, token: &RefreshToken) -> RepoResult<()> {
        self.tokens()
            .insert_one(TokenDoc::from(token))
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find_by_hash(&self, token_hash: &str) -> RepoResult<Option<RefreshToken>> {
        Ok(self
            .tokens()
            .find_one(doc! { "token_hash": token_hash })
            .await
            .map_err(map_err)?
            .map(RefreshToken::from))
    }

    async fn rotate(
        &self,
        old_id: Uuid,
        new: &RefreshToken,
        now: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let mut session = self.client.start_session().await.map_err(map_err)?;
        session.start_transaction().await.map_err(map_err)?;
        let res = self
            .tokens()
            .update_one(
                doc! { "_id": buuid(old_id), "revoked_at": null },
                doc! { "$set": { "revoked_at": bdt(now) } },
            )
            .session(&mut session)
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            session.abort_transaction().await.map_err(map_err)?;
            return Ok(false);
        }
        self.tokens()
            .insert_one(TokenDoc::from(new))
            .session(&mut session)
            .await
            .map_err(map_err)?;
        session.commit_transaction().await.map_err(map_err)?;
        Ok(true)
    }

    async fn revoke(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        self.tokens()
            .update_one(
                doc! { "_id": buuid(id), "revoked_at": null },
                doc! { "$set": { "revoked_at": bdt(now) } },
            )
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_session: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        let mut filter = doc! { "user_id": buuid(user_id), "revoked_at": null };
        if let Some(keep) = except_session {
            filter.insert("session_id", doc! { "$ne": buuid(keep) });
        }
        self.tokens()
            .update_many(filter, doc! { "$set": { "revoked_at": bdt(now) } })
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn list_active_for_user(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<Vec<RefreshToken>> {
        let docs: Vec<TokenDoc> = self
            .tokens()
            .find(doc! {
                "user_id": buuid(user_id),
                "revoked_at": null,
                "expires_at": { "$gt": bdt(now) },
            })
            .sort(doc! { "_id": -1 })
            .await
            .map_err(map_err)?
            .try_collect()
            .await
            .map_err(map_err)?;
        Ok(docs.into_iter().map(RefreshToken::from).collect())
    }

    async fn revoke_session(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let res = self
            .tokens()
            .update_many(
                doc! {
                    "user_id": buuid(user_id),
                    "revoked_at": null,
                    "$or": [
                        { "session_id": buuid(session_id) },
                        // Pre-session documents: the token id is the session id.
                        { "session_id": null, "_id": buuid(session_id) },
                    ],
                },
                doc! { "$set": { "revoked_at": bdt(now) } },
            )
            .await
            .map_err(map_err)?;
        Ok(res.modified_count > 0)
    }
}

#[async_trait]
impl ProjectRepo for MongoStore {
    async fn create(&self, project: &Project) -> RepoResult<()> {
        self.projects()
            .insert_one(ProjectDoc::from(project))
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Project>> {
        self.projects()
            .find_one(doc! { "_id": buuid(id), "deleted_at": null })
            .await
            .map_err(map_err)?
            .map(Project::try_from)
            .transpose()
    }

    async fn list(
        &self,
        owner_id: Uuid,
        filter: &ProjectFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Project>> {
        let mut query = doc! { "owner_id": buuid(owner_id), "deleted_at": null };
        if let Some(q) = filter.q.as_deref() {
            query.insert("name", doc! { "$regex": regex_escape(q), "$options": "i" });
        }
        find_page(&self.projects(), query, page, |p: &Project| p.id).await
    }

    async fn update(&self, project: &Project) -> RepoResult<()> {
        let res = self
            .projects()
            .replace_one(doc! { "_id": buuid(project.id) }, ProjectDoc::from(project))
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let mut session = self.client.start_session().await.map_err(map_err)?;
        session.start_transaction().await.map_err(map_err)?;
        let res = self
            .projects()
            .update_one(
                doc! { "_id": buuid(id), "deleted_at": null },
                doc! { "$set": { "deleted_at": bdt(now) } },
            )
            .session(&mut session)
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            session.abort_transaction().await.map_err(map_err)?;
            return Err(RepoError::NotFound);
        }
        self.tasks()
            .update_many(
                doc! { "project_id": buuid(id), "deleted_at": null },
                doc! { "$set": { "deleted_at": bdt(now) } },
            )
            .session(&mut session)
            .await
            .map_err(map_err)?;
        session.commit_transaction().await.map_err(map_err)
    }
}

#[async_trait]
impl TaskRepo for MongoStore {
    async fn create(&self, task: &Task) -> RepoResult<()> {
        self.tasks()
            .insert_one(TaskDoc::from(task))
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Task>> {
        self.tasks()
            .find_one(doc! { "_id": buuid(id), "deleted_at": null })
            .await
            .map_err(map_err)?
            .map(Task::try_from)
            .transpose()
    }

    async fn list(
        &self,
        project_id: Uuid,
        filter: &TaskFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Task>> {
        let mut query = doc! { "project_id": buuid(project_id), "deleted_at": null };
        if let Some(status) = filter.status {
            query.insert("status", status.as_str());
        }
        if let Some(priority) = filter.priority {
            query.insert("priority", priority.as_str());
        }
        if let Some(q) = filter.q.as_deref() {
            query.insert("title", doc! { "$regex": regex_escape(q), "$options": "i" });
        }
        find_page(&self.tasks(), query, page, |t: &Task| t.id).await
    }

    async fn update(&self, task: &Task) -> RepoResult<()> {
        let res = self
            .tasks()
            .replace_one(doc! { "_id": buuid(task.id) }, TaskDoc::from(task))
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let res = self
            .tasks()
            .update_one(
                doc! { "_id": buuid(id), "deleted_at": null },
                doc! { "$set": { "deleted_at": bdt(now) } },
            )
            .await
            .map_err(map_err)?;
        if res.matched_count == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::regex_escape;

    #[test]
    fn regex_metacharacters_are_escaped() {
        assert_eq!(regex_escape("a.b*(c)"), r"a\.b\*\(c\)");
        assert_eq!(regex_escape("plain"), "plain");
    }
}
