//! Conversions between SeaORM models and domain types.

use domain::{IdempotencyRecord, Job, OneTimeToken, Project, RefreshToken, RepoError, Task, User};
use sea_orm::ActiveValue::Set;

use crate::entities::{
    idempotency_keys, jobs, one_time_tokens, projects, refresh_tokens, tasks, users,
};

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
            email_verified_at: m.email_verified_at,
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
        email_verified_at: Set(u.email_verified_at),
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
            // Pre-session tokens are treated as single-token sessions.
            session_id: m.session_id.unwrap_or(m.id),
            session_started_at: m.session_started_at.unwrap_or(m.created_at),
            user_agent: m.user_agent,
            ip: m.ip,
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
        session_id: Set(Some(t.session_id)),
        session_started_at: Set(Some(t.session_started_at)),
        user_agent: Set(t.user_agent.clone()),
        ip: Set(t.ip.clone()),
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

impl TryFrom<one_time_tokens::Model> for OneTimeToken {
    type Error = RepoError;

    fn try_from(m: one_time_tokens::Model) -> Result<Self, Self::Error> {
        Ok(OneTimeToken {
            id: m.id,
            user_id: m.user_id,
            purpose: parse(&m.purpose)?,
            token_hash: m.token_hash,
            expires_at: m.expires_at,
            used_at: m.used_at,
            created_at: m.created_at,
        })
    }
}

pub fn one_time_token_active(t: &OneTimeToken) -> one_time_tokens::ActiveModel {
    one_time_tokens::ActiveModel {
        id: Set(t.id),
        user_id: Set(t.user_id),
        purpose: Set(t.purpose.as_str().to_owned()),
        token_hash: Set(t.token_hash.clone()),
        expires_at: Set(t.expires_at),
        used_at: Set(t.used_at),
        created_at: Set(t.created_at),
    }
}

impl TryFrom<jobs::Model> for Job {
    type Error = RepoError;

    fn try_from(m: jobs::Model) -> Result<Self, Self::Error> {
        Ok(Job {
            id: m.id,
            kind: m.kind,
            payload: m.payload,
            status: parse(&m.status)?,
            attempts: u32::try_from(m.attempts).map_err(RepoError::backend)?,
            max_attempts: u32::try_from(m.max_attempts).map_err(RepoError::backend)?,
            run_at: m.run_at,
            locked_until: m.locked_until,
            last_error: m.last_error,
            created_at: m.created_at,
            updated_at: m.updated_at,
        })
    }
}

pub fn job_active(j: &Job) -> Result<jobs::ActiveModel, RepoError> {
    Ok(jobs::ActiveModel {
        id: Set(j.id),
        kind: Set(j.kind.clone()),
        payload: Set(j.payload.clone()),
        status: Set(j.status.as_str().to_owned()),
        attempts: Set(i32::try_from(j.attempts).map_err(RepoError::backend)?),
        max_attempts: Set(i32::try_from(j.max_attempts).map_err(RepoError::backend)?),
        run_at: Set(j.run_at),
        locked_until: Set(j.locked_until),
        last_error: Set(j.last_error.clone()),
        created_at: Set(j.created_at),
        updated_at: Set(j.updated_at),
    })
}

impl TryFrom<idempotency_keys::Model> for IdempotencyRecord {
    type Error = RepoError;

    fn try_from(m: idempotency_keys::Model) -> Result<Self, Self::Error> {
        Ok(IdempotencyRecord {
            key: m.id,
            fingerprint: m.fingerprint,
            status: m
                .status
                .map(u16::try_from)
                .transpose()
                .map_err(RepoError::backend)?,
            content_type: m.content_type,
            body: m.body,
            created_at: m.created_at,
            expires_at: m.expires_at,
        })
    }
}

pub fn idempotency_active(r: &IdempotencyRecord) -> idempotency_keys::ActiveModel {
    idempotency_keys::ActiveModel {
        id: Set(r.key.clone()),
        fingerprint: Set(r.fingerprint.clone()),
        status: Set(r.status.map(i32::from)),
        content_type: Set(r.content_type.clone()),
        body: Set(r.body.clone()),
        created_at: Set(r.created_at),
        expires_at: Set(r.expires_at),
    }
}
