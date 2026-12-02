use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::{
    Database, Page, PageRequest, Project, ProjectFilter, ProjectRepo, RefreshToken, RepoError,
    SortDir, Task, TaskFilter, TaskRepo, TokenRepo, User, UserRepo, repo::RepoResult,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, Order, QueryFilter, QueryOrder,
    QuerySelect, TransactionTrait,
    sea_query::{Expr, ExprTrait, Func, LikeExpr},
};
use uuid::Uuid;

use crate::{
    SqlStore,
    convert::{project_active, task_active, token_active, user_active},
    entities::{projects, refresh_tokens, tasks, users},
    map_err,
};

const LIKE_ESCAPE: char = '!';

/// Case-insensitive "contains" that behaves the same on every dialect.
///
/// PostgreSQL's `LIKE` is case-sensitive, MySQL's depends on the collation and
/// SQLite's only folds ASCII, so both sides are lower-cased explicitly. `%` and
/// `_` in user input are escaped so they match literally. `!` is the escape
/// character because backslash handling differs between MySQL and the others.
fn contains_ci<C: ColumnTrait>(col: C, needle: &str) -> Expr {
    let mut pattern = String::with_capacity(needle.len() + 2);
    pattern.push('%');
    for ch in needle.to_lowercase().chars() {
        if matches!(ch, '%' | '_' | LIKE_ESCAPE) {
            pattern.push(LIKE_ESCAPE);
        }
        pattern.push(ch);
    }
    pattern.push('%');
    Expr::expr(Func::lower(Expr::col(col))).like(LikeExpr::new(pattern).escape(LIKE_ESCAPE))
}

/// Keyset condition + ordering on the UUID v7 primary key.
pub(crate) fn keyset<C: ColumnTrait>(id: C, page: &PageRequest) -> (Condition, Order) {
    let mut cond = Condition::all();
    let order = match page.dir {
        SortDir::Asc => {
            if let Some(after) = page.after {
                cond = cond.add(id.gt(after));
            }
            Order::Asc
        }
        SortDir::Desc => {
            if let Some(after) = page.after {
                cond = cond.add(id.lt(after));
            }
            Order::Desc
        }
    };
    (cond, order)
}

async fn insert_user<C: ConnectionTrait>(db: &C, u: &User) -> RepoResult<()> {
    users::Entity::insert(user_active(u))
        .exec_without_returning(db)
        .await
        .map(|_| ())
        .map_err(map_err)
}

#[async_trait]
impl Database for SqlStore {
    fn backend(&self) -> &'static str {
        self.backend_name()
    }

    async fn ping(&self) -> RepoResult<()> {
        self.db.ping().await.map_err(map_err)
    }
}

#[async_trait]
impl UserRepo for SqlStore {
    async fn create(&self, user: &User) -> RepoResult<()> {
        insert_user(&self.db, user).await
    }

    async fn find_by_id(&self, id: Uuid) -> RepoResult<Option<User>> {
        users::Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(User::try_from)
            .transpose()
    }

    async fn find_by_email(&self, email: &str) -> RepoResult<Option<User>> {
        users::Entity::find()
            .filter(users::Column::Email.eq(email))
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(User::try_from)
            .transpose()
    }

    async fn list(&self, page: &PageRequest) -> RepoResult<Page<User>> {
        let (cond, order) = keyset(users::Column::Id, page);
        let rows = users::Entity::find()
            .filter(cond)
            .order_by(users::Column::Id, order)
            .limit(page.fetch_limit())
            .all(&self.db)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(User::try_from)
            .collect::<RepoResult<Vec<_>>>()?;
        Ok(Page::from_overfetch(rows, page, |u| u.id))
    }

    async fn update(&self, user: &User) -> RepoResult<()> {
        let res = users::Entity::update_many()
            .set(user_active(user))
            .filter(users::Column::Id.eq(user.id))
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        // MySQL reports 0 affected rows when nothing changed, so only treat 0
        // as "not found" after checking.
        if res.rows_affected == 0 && self.find_by_id(user.id).await?.is_none() {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }
}

#[async_trait]
impl TokenRepo for SqlStore {
    async fn insert(&self, token: &RefreshToken) -> RepoResult<()> {
        refresh_tokens::Entity::insert(token_active(token))
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find_by_hash(&self, token_hash: &str) -> RepoResult<Option<RefreshToken>> {
        Ok(refresh_tokens::Entity::find()
            .filter(refresh_tokens::Column::TokenHash.eq(token_hash))
            .one(&self.db)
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
        let txn = self.db.begin().await.map_err(map_err)?;
        // The `revoked_at IS NULL` guard makes concurrent rotations of the
        // same token serialize on the row: only one of them sees 1 row.
        let res = refresh_tokens::Entity::update_many()
            .col_expr(refresh_tokens::Column::RevokedAt, Expr::value(now))
            .filter(refresh_tokens::Column::Id.eq(old_id))
            .filter(refresh_tokens::Column::RevokedAt.is_null())
            .exec(&txn)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Ok(false);
        }
        refresh_tokens::Entity::insert(token_active(new))
            .exec_without_returning(&txn)
            .await
            .map_err(map_err)?;
        txn.commit().await.map_err(map_err)?;
        Ok(true)
    }

    async fn revoke(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        refresh_tokens::Entity::update_many()
            .col_expr(refresh_tokens::Column::RevokedAt, Expr::value(now))
            .filter(refresh_tokens::Column::Id.eq(id))
            .filter(refresh_tokens::Column::RevokedAt.is_null())
            .exec(&self.db)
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
        let mut query = refresh_tokens::Entity::update_many()
            .col_expr(refresh_tokens::Column::RevokedAt, Expr::value(now))
            .filter(refresh_tokens::Column::UserId.eq(user_id))
            .filter(refresh_tokens::Column::RevokedAt.is_null());
        if let Some(keep) = except_session {
            // `session_id <> keep` is NULL (not true) for legacy rows, so
            // include those explicitly.
            query = query.filter(
                Condition::any()
                    .add(refresh_tokens::Column::SessionId.ne(keep))
                    .add(refresh_tokens::Column::SessionId.is_null()),
            );
        }
        query.exec(&self.db).await.map(|_| ()).map_err(map_err)
    }

    async fn list_active_for_user(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<Vec<RefreshToken>> {
        Ok(refresh_tokens::Entity::find()
            .filter(refresh_tokens::Column::UserId.eq(user_id))
            .filter(refresh_tokens::Column::RevokedAt.is_null())
            .filter(refresh_tokens::Column::ExpiresAt.gt(now))
            .order_by(refresh_tokens::Column::Id, Order::Desc)
            .all(&self.db)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(RefreshToken::from)
            .collect())
    }

    async fn revoke_session(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let res = refresh_tokens::Entity::update_many()
            .col_expr(refresh_tokens::Column::RevokedAt, Expr::value(now))
            .filter(refresh_tokens::Column::UserId.eq(user_id))
            .filter(refresh_tokens::Column::RevokedAt.is_null())
            .filter(
                Condition::any()
                    .add(refresh_tokens::Column::SessionId.eq(session_id))
                    // Legacy rows: the token id is the session id.
                    .add(
                        Condition::all()
                            .add(refresh_tokens::Column::SessionId.is_null())
                            .add(refresh_tokens::Column::Id.eq(session_id)),
                    ),
            )
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        Ok(res.rows_affected > 0)
    }
}

#[async_trait]
impl ProjectRepo for SqlStore {
    async fn create(&self, project: &Project) -> RepoResult<()> {
        projects::Entity::insert(project_active(project))
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Project>> {
        Ok(projects::Entity::find_by_id(id)
            .filter(projects::Column::DeletedAt.is_null())
            .one(&self.db)
            .await
            .map_err(map_err)?
            .map(Project::from))
    }

    async fn list(
        &self,
        owner_id: Uuid,
        filter: &ProjectFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Project>> {
        let (cond, order) = keyset(projects::Column::Id, page);
        let mut query = projects::Entity::find()
            .filter(projects::Column::OwnerId.eq(owner_id))
            .filter(projects::Column::DeletedAt.is_null())
            .filter(cond);
        if let Some(q) = filter.q.as_deref() {
            query = query.filter(contains_ci(projects::Column::Name, q));
        }
        let rows = query
            .order_by(projects::Column::Id, order)
            .limit(page.fetch_limit())
            .all(&self.db)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(Project::from)
            .collect();
        Ok(Page::from_overfetch(rows, page, |p: &Project| p.id))
    }

    async fn update(&self, project: &Project) -> RepoResult<()> {
        let res = projects::Entity::update_many()
            .set(project_active(project))
            .filter(projects::Column::Id.eq(project.id))
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 && ProjectRepo::find(self, project.id).await?.is_none() {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let txn = self.db.begin().await.map_err(map_err)?;
        let res = projects::Entity::update_many()
            .col_expr(projects::Column::DeletedAt, Expr::value(now))
            .filter(projects::Column::Id.eq(id))
            .filter(projects::Column::DeletedAt.is_null())
            .exec(&txn)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 {
            txn.rollback().await.map_err(map_err)?;
            return Err(RepoError::NotFound);
        }
        tasks::Entity::update_many()
            .col_expr(tasks::Column::DeletedAt, Expr::value(now))
            .filter(tasks::Column::ProjectId.eq(id))
            .filter(tasks::Column::DeletedAt.is_null())
            .exec(&txn)
            .await
            .map_err(map_err)?;
        txn.commit().await.map_err(map_err)
    }
}

#[async_trait]
impl TaskRepo for SqlStore {
    async fn create(&self, task: &Task) -> RepoResult<()> {
        tasks::Entity::insert(task_active(task))
            .exec_without_returning(&self.db)
            .await
            .map(|_| ())
            .map_err(map_err)
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Task>> {
        tasks::Entity::find_by_id(id)
            .filter(tasks::Column::DeletedAt.is_null())
            .one(&self.db)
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
        let (cond, order) = keyset(tasks::Column::Id, page);
        let mut query = tasks::Entity::find()
            .filter(tasks::Column::ProjectId.eq(project_id))
            .filter(tasks::Column::DeletedAt.is_null())
            .filter(cond);
        if let Some(status) = filter.status {
            query = query.filter(tasks::Column::Status.eq(status.as_str()));
        }
        if let Some(priority) = filter.priority {
            query = query.filter(tasks::Column::Priority.eq(priority.as_str()));
        }
        if let Some(q) = filter.q.as_deref() {
            query = query.filter(contains_ci(tasks::Column::Title, q));
        }
        let rows = query
            .order_by(tasks::Column::Id, order)
            .limit(page.fetch_limit())
            .all(&self.db)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(Task::try_from)
            .collect::<RepoResult<Vec<_>>>()?;
        Ok(Page::from_overfetch(rows, page, |t| t.id))
    }

    async fn update(&self, task: &Task) -> RepoResult<()> {
        let res = tasks::Entity::update_many()
            .set(task_active(task))
            .filter(tasks::Column::Id.eq(task.id))
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 && TaskRepo::find(self, task.id).await?.is_none() {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let res = tasks::Entity::update_many()
            .col_expr(tasks::Column::DeletedAt, Expr::value(now))
            .filter(tasks::Column::Id.eq(id))
            .filter(tasks::Column::DeletedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(map_err)?;
        if res.rows_affected == 0 {
            return Err(RepoError::NotFound);
        }
        Ok(())
    }
}
