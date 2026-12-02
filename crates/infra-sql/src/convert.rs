//! Conversions between SeaORM models and domain types.

use domain::{Project, RefreshToken, RepoError, Task, User};
use sea_orm::ActiveValue::Set;

use crate::entities::{projects, refresh_tokens, tasks, users};

fn parse<T: std::str::FromStr>(value: &str) -> Result<T, RepoError>
where
    T::Err: std::fmt::Display,
{
    value.parse().map_err(RepoError::backend)
}

impl TryFrom<users::Model> for User {
    type Error = RepoError;

    fn try_from(m: users::Model) -> Result<Self, Self::Error> {
        Ok(User {
            id: m.id,
            email: m.email,
            password_hash: m.password_hash,
            name: m.name,
            role: parse(&m.role)?,
            is_active: m.is_active,
            created_at: m.created_at,
            updated_at: m.updated_at,
        })
    }
}

/// Every column is `Set`, so the same value works for insert and for a full
/// row update.
pub fn user_active(u: &User) -> users::ActiveModel {
    users::ActiveModel {
        id: Set(u.id),
        email: Set(u.email.clone()),
        password_hash: Set(u.password_hash.clone()),
        name: Set(u.name.clone()),
        role: Set(u.role.as_str().to_owned()),
        is_active: Set(u.is_active),
        created_at: Set(u.created_at),
        updated_at: Set(u.updated_at),
    }
}

impl From<refresh_tokens::Model> for RefreshToken {
    fn from(m: refresh_tokens::Model) -> Self {
        RefreshToken {
            id: m.id,
            user_id: m.user_id,
            token_hash: m.token_hash,
            expires_at: m.expires_at,
            revoked_at: m.revoked_at,
            created_at: m.created_at,
        }
    }
}

pub fn token_active(t: &RefreshToken) -> refresh_tokens::ActiveModel {
    refresh_tokens::ActiveModel {
        id: Set(t.id),
        user_id: Set(t.user_id),
        token_hash: Set(t.token_hash.clone()),
        expires_at: Set(t.expires_at),
        revoked_at: Set(t.revoked_at),
        created_at: Set(t.created_at),
    }
}

impl From<projects::Model> for Project {
    fn from(m: projects::Model) -> Self {
        Project {
            id: m.id,
            owner_id: m.owner_id,
            name: m.name,
            description: m.description,
            created_at: m.created_at,
            updated_at: m.updated_at,
            deleted_at: m.deleted_at,
        }
    }
}

pub fn project_active(p: &Project) -> projects::ActiveModel {
    projects::ActiveModel {
        id: Set(p.id),
        owner_id: Set(p.owner_id),
        name: Set(p.name.clone()),
        description: Set(p.description.clone()),
        created_at: Set(p.created_at),
        updated_at: Set(p.updated_at),
        deleted_at: Set(p.deleted_at),
    }
}

impl TryFrom<tasks::Model> for Task {
    type Error = RepoError;

    fn try_from(m: tasks::Model) -> Result<Self, Self::Error> {
        Ok(Task {
            id: m.id,
            project_id: m.project_id,
            title: m.title,
            description: m.description,
            status: parse(&m.status)?,
            priority: parse(&m.priority)?,
            due_at: m.due_at,
            created_at: m.created_at,
            updated_at: m.updated_at,
            deleted_at: m.deleted_at,
        })
    }
}

pub fn task_active(t: &Task) -> tasks::ActiveModel {
    tasks::ActiveModel {
        id: Set(t.id),
        project_id: Set(t.project_id),
        title: Set(t.title.clone()),
        description: Set(t.description.clone()),
        status: Set(t.status.as_str().to_owned()),
        priority: Set(t.priority.as_str().to_owned()),
        due_at: Set(t.due_at),
        created_at: Set(t.created_at),
        updated_at: Set(t.updated_at),
        deleted_at: Set(t.deleted_at),
    }
}
