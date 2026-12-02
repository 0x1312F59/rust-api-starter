//! In-memory backend (`DATABASE_URL=memory://`).
//!
//! Data lives in `BTreeMap`s keyed by UUID v7, so iteration order is creation
//! order, the same ordering the SQL and MongoDB backends use. Useful for unit
//! tests and for trying the API without running a database. Everything is lost
//! on restart.

use std::{
    collections::BTreeMap,
    ops::Bound,
    sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use domain::{
    Database, IdempotencyRecord, Job, OneTimeToken, Page, PageRequest, Project, ProjectFilter,
    ProjectRepo, RefreshToken, RepoError, Repos, SortDir, Task, TaskFilter, TaskRepo, TokenRepo,
    User, UserRepo, repo::RepoResult,
};

mod system;
// xtask:memory-modules
use uuid::Uuid;

#[derive(Default)]
struct State {
    users: BTreeMap<Uuid, User>,
    tokens: BTreeMap<Uuid, RefreshToken>,
    projects: BTreeMap<Uuid, Project>,
    tasks: BTreeMap<Uuid, Task>,
    one_time_tokens: BTreeMap<Uuid, OneTimeToken>,
    jobs: BTreeMap<Uuid, Job>,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    // xtask:memory-state
}

#[derive(Default)]
pub struct MemoryStore {
    state: RwLock<State>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Convenience: a fresh store wrapped as [`Repos`].
    pub fn repos() -> Repos {
        Repos::from_single(Arc::new(Self::new()))
    }

    // A panic while holding the lock cannot leave a map half-updated (every
    // mutation is a single insert), so recovering from poisoning is safe.
    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// Walks `map` in `page.dir` order starting after `page.after`, keeping rows
/// that match `keep`, and builds a page.
fn paginate<T: Clone>(
    map: &BTreeMap<Uuid, T>,
    page: &PageRequest,
    keep: impl Fn(&T) -> bool,
) -> Page<T> {
    let range = match (page.dir, page.after) {
        (SortDir::Asc, Some(after)) => (Bound::Excluded(after), Bound::Unbounded),
        (SortDir::Desc, Some(after)) => (Bound::Unbounded, Bound::Excluded(after)),
        (_, None) => (Bound::Unbounded, Bound::Unbounded),
    };
    let take = usize::try_from(page.fetch_limit()).unwrap_or(usize::MAX);
    let iter = map.range(range);
    let rows: Vec<(Uuid, T)> = match page.dir {
        SortDir::Asc => iter
            .filter(|(_, v)| keep(v))
            .take(take)
            .map(|(k, v)| (*k, v.clone()))
            .collect(),
        SortDir::Desc => iter
            .rev()
            .filter(|(_, v)| keep(v))
            .take(take)
            .map(|(k, v)| (*k, v.clone()))
            .collect(),
    };
    Page::from_overfetch(rows, page, |(id, _)| *id).map(|(_, v)| v)
}

fn contains_ci(haystack: &str, needle: &Option<String>) -> bool {
    needle
        .as_deref()
        .is_none_or(|n| haystack.to_lowercase().contains(&n.to_lowercase()))
}

#[async_trait]
impl Database for MemoryStore {
    fn backend(&self) -> &'static str {
        "memory"
    }

    async fn ping(&self) -> RepoResult<()> {
        Ok(())
    }
}

#[async_trait]
impl UserRepo for MemoryStore {
    async fn create(&self, user: &User) -> RepoResult<()> {
        let mut s = self.write();
        if s.users.values().any(|u| u.email == user.email) {
            return Err(RepoError::Conflict("users.email".into()));
        }
        s.users.insert(user.id, user.clone());
        Ok(())
    }

    async fn find_by_id(&self, id: Uuid) -> RepoResult<Option<User>> {
        Ok(self.read().users.get(&id).cloned())
    }

    async fn find_by_email(&self, email: &str) -> RepoResult<Option<User>> {
        Ok(self
            .read()
            .users
            .values()
            .find(|u| u.email == email)
            .cloned())
    }

    async fn list(&self, page: &PageRequest) -> RepoResult<Page<User>> {
        Ok(paginate(&self.read().users, page, |_| true))
    }

    async fn update(&self, user: &User) -> RepoResult<()> {
        let mut s = self.write();
        let slot = s.users.get_mut(&user.id).ok_or(RepoError::NotFound)?;
        *slot = user.clone();
        Ok(())
    }
}

#[async_trait]
impl TokenRepo for MemoryStore {
    async fn insert(&self, token: &RefreshToken) -> RepoResult<()> {
        self.write().tokens.insert(token.id, token.clone());
        Ok(())
    }

    async fn find_by_hash(&self, token_hash: &str) -> RepoResult<Option<RefreshToken>> {
        Ok(self
            .read()
            .tokens
            .values()
            .find(|t| t.token_hash == token_hash)
            .cloned())
    }

    async fn rotate(
        &self,
        old_id: Uuid,
        new: &RefreshToken,
        now: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let mut s = self.write();
        match s.tokens.get_mut(&old_id) {
            Some(old) if old.revoked_at.is_none() => old.revoked_at = Some(now),
            _ => return Ok(false),
        }
        s.tokens.insert(new.id, new.clone());
        Ok(true)
    }

    async fn revoke(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        if let Some(t) = self.write().tokens.get_mut(&id) {
            t.revoked_at.get_or_insert(now);
        }
        Ok(())
    }

    async fn revoke_all_for_user(
        &self,
        user_id: Uuid,
        except_session: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> RepoResult<()> {
        for t in self.write().tokens.values_mut() {
            if t.user_id == user_id && Some(t.session_id) != except_session {
                t.revoked_at.get_or_insert(now);
            }
        }
        Ok(())
    }

    async fn list_active_for_user(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<Vec<RefreshToken>> {
        Ok(self
            .read()
            .tokens
            .values()
            .filter(|t| t.user_id == user_id && t.revoked_at.is_none() && t.expires_at > now)
            .cloned()
            .collect())
    }

    async fn revoke_session(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        now: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let mut revoked = false;
        for t in self.write().tokens.values_mut() {
            if t.user_id == user_id && t.session_id == session_id && t.revoked_at.is_none() {
                t.revoked_at = Some(now);
                revoked = true;
            }
        }
        Ok(revoked)
    }
}

#[async_trait]
impl ProjectRepo for MemoryStore {
    async fn create(&self, project: &Project) -> RepoResult<()> {
        self.write().projects.insert(project.id, project.clone());
        Ok(())
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Project>> {
        Ok(self
            .read()
            .projects
            .get(&id)
            .filter(|p| p.deleted_at.is_none())
            .cloned())
    }

    async fn list(
        &self,
        owner_id: Uuid,
        filter: &ProjectFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Project>> {
        Ok(paginate(&self.read().projects, page, |p| {
            p.owner_id == owner_id && p.deleted_at.is_none() && contains_ci(&p.name, &filter.q)
        }))
    }

    async fn update(&self, project: &Project) -> RepoResult<()> {
        let mut s = self.write();
        let slot = s.projects.get_mut(&project.id).ok_or(RepoError::NotFound)?;
        *slot = project.clone();
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let mut s = self.write();
        let project = s.projects.get_mut(&id).ok_or(RepoError::NotFound)?;
        project.deleted_at.get_or_insert(now);
        for t in s.tasks.values_mut().filter(|t| t.project_id == id) {
            t.deleted_at.get_or_insert(now);
        }
        Ok(())
    }
}

#[async_trait]
impl TaskRepo for MemoryStore {
    async fn create(&self, task: &Task) -> RepoResult<()> {
        self.write().tasks.insert(task.id, task.clone());
        Ok(())
    }

    async fn find(&self, id: Uuid) -> RepoResult<Option<Task>> {
        Ok(self
            .read()
            .tasks
            .get(&id)
            .filter(|t| t.deleted_at.is_none())
            .cloned())
    }

    async fn list(
        &self,
        project_id: Uuid,
        filter: &TaskFilter,
        page: &PageRequest,
    ) -> RepoResult<Page<Task>> {
        Ok(paginate(&self.read().tasks, page, |t| {
            t.project_id == project_id
                && t.deleted_at.is_none()
                && filter.status.is_none_or(|s| t.status == s)
                && filter.priority.is_none_or(|p| t.priority == p)
                && contains_ci(&t.title, &filter.q)
        }))
    }

    async fn update(&self, task: &Task) -> RepoResult<()> {
        let mut s = self.write();
        let slot = s.tasks.get_mut(&task.id).ok_or(RepoError::NotFound)?;
        *slot = task.clone();
        Ok(())
    }

    async fn soft_delete(&self, id: Uuid, now: DateTime<Utc>) -> RepoResult<()> {
        let mut s = self.write();
        let task = s.tasks.get_mut(&id).ok_or(RepoError::NotFound)?;
        task.deleted_at.get_or_insert(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{Role, new_id, time::now};

    fn user(email: &str) -> User {
        let t = now();
        User {
            id: new_id(),
            email: email.into(),
            password_hash: "x".into(),
            name: "n".into(),
            role: Role::User,
            is_active: true,
            email_verified_at: None,
            created_at: t,
            updated_at: t,
        }
    }

    #[tokio::test]
    async fn duplicate_email_is_a_conflict() {
        let store = MemoryStore::new();
        UserRepo::create(&store, &user("a@x.io")).await.unwrap();
        let err = UserRepo::create(&store, &user("a@x.io")).await.unwrap_err();
        assert!(matches!(err, RepoError::Conflict(_)));
    }

    #[tokio::test]
    async fn pagination_walks_both_directions() {
        let store = MemoryStore::new();
        let mut ids = vec![];
        for i in 0..5 {
            let u = user(&format!("{i}@x.io"));
            ids.push(u.id);
            UserRepo::create(&store, &u).await.unwrap();
        }

        let mut seen = vec![];
        let mut after = None;
        loop {
            let page = UserRepo::list(&store, &PageRequest::new(Some(2), after, SortDir::Asc))
                .await
                .unwrap();
            seen.extend(page.items.iter().map(|u| u.id));
            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, ids);

        let desc = UserRepo::list(&store, &PageRequest::new(Some(2), None, SortDir::Desc))
            .await
            .unwrap();
        assert_eq!(desc.items[0].id, ids[4]);
    }
}
