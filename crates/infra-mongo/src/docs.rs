//! BSON document shapes and their conversions to domain types.

use chrono::{DateTime, Utc};
use domain::{IdempotencyRecord, Job, OneTimeToken, Project, RefreshToken, RepoError, Task, User};
use mongodb::bson;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn buuid(id: Uuid) -> bson::Uuid {
    bson::Uuid::from_bytes(id.into_bytes())
}

pub(crate) fn uuid(id: bson::Uuid) -> Uuid {
    Uuid::from_bytes(id.bytes())
}

pub fn bdt(ts: DateTime<Utc>) -> bson::DateTime {
    bson::DateTime::from_millis(ts.timestamp_millis())
}

pub(crate) fn dt(ts: bson::DateTime) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ts.timestamp_millis()).unwrap_or_default()
}

fn parse<T: std::str::FromStr>(value: &str) -> Result<T, RepoError>
where
    T::Err: std::fmt::Display,
{
    value.parse().map_err(RepoError::backend)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    email: String,
    password_hash: String,
    name: String,
    role: String,
    is_active: bool,
    #[serde(default)]
    email_verified_at: Option<bson::DateTime>,
    created_at: bson::DateTime,
    updated_at: bson::DateTime,
}

impl From<&User> for UserDoc {
    fn from(u: &User) -> Self {
        Self {
            id: buuid(u.id),
            email: u.email.clone(),
            password_hash: u.password_hash.clone(),
            name: u.name.clone(),
            role: u.role.as_str().to_owned(),
            is_active: u.is_active,
            email_verified_at: u.email_verified_at.map(bdt),
            created_at: bdt(u.created_at),
            updated_at: bdt(u.updated_at),
        }
    }
}

impl TryFrom<UserDoc> for User {
    type Error = RepoError;

    fn try_from(d: UserDoc) -> Result<Self, Self::Error> {
        Ok(User {
            id: uuid(d.id),
            email: d.email,
            password_hash: d.password_hash,
            name: d.name,
            role: parse(&d.role)?,
            is_active: d.is_active,
            email_verified_at: d.email_verified_at.map(dt),
            created_at: dt(d.created_at),
            updated_at: dt(d.updated_at),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TokenDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    user_id: bson::Uuid,
    token_hash: String,
    expires_at: bson::DateTime,
    revoked_at: Option<bson::DateTime>,
    created_at: bson::DateTime,
    // Optional so documents written before sessions existed still load.
    #[serde(default)]
    session_id: Option<bson::Uuid>,
    #[serde(default)]
    session_started_at: Option<bson::DateTime>,
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    ip: Option<String>,
}

impl From<&RefreshToken> for TokenDoc {
    fn from(t: &RefreshToken) -> Self {
        Self {
            id: buuid(t.id),
            user_id: buuid(t.user_id),
            token_hash: t.token_hash.clone(),
            expires_at: bdt(t.expires_at),
            revoked_at: t.revoked_at.map(bdt),
            created_at: bdt(t.created_at),
            session_id: Some(buuid(t.session_id)),
            session_started_at: Some(bdt(t.session_started_at)),
            user_agent: t.user_agent.clone(),
            ip: t.ip.clone(),
        }
    }
}

impl From<TokenDoc> for RefreshToken {
    fn from(d: TokenDoc) -> Self {
        RefreshToken {
            id: uuid(d.id),
            user_id: uuid(d.user_id),
            token_hash: d.token_hash,
            expires_at: dt(d.expires_at),
            revoked_at: d.revoked_at.map(dt),
            created_at: dt(d.created_at),
            session_id: d.session_id.map_or_else(|| uuid(d.id), uuid),
            session_started_at: dt(d.session_started_at.unwrap_or(d.created_at)),
            user_agent: d.user_agent,
            ip: d.ip,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    owner_id: bson::Uuid,
    name: String,
    description: Option<String>,
    created_at: bson::DateTime,
    updated_at: bson::DateTime,
    deleted_at: Option<bson::DateTime>,
}

impl From<&Project> for ProjectDoc {
    fn from(p: &Project) -> Self {
        Self {
            id: buuid(p.id),
            owner_id: buuid(p.owner_id),
            name: p.name.clone(),
            description: p.description.clone(),
            created_at: bdt(p.created_at),
            updated_at: bdt(p.updated_at),
            deleted_at: p.deleted_at.map(bdt),
        }
    }
}

// Fallible only to fit `find_page`, which is generic over `TryFrom`.
impl TryFrom<ProjectDoc> for Project {
    type Error = RepoError;

    fn try_from(d: ProjectDoc) -> Result<Self, Self::Error> {
        Ok(Project {
            id: uuid(d.id),
            owner_id: uuid(d.owner_id),
            name: d.name,
            description: d.description,
            created_at: dt(d.created_at),
            updated_at: dt(d.updated_at),
            deleted_at: d.deleted_at.map(dt),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TaskDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    project_id: bson::Uuid,
    title: String,
    description: Option<String>,
    status: String,
    priority: String,
    due_at: Option<bson::DateTime>,
    created_at: bson::DateTime,
    updated_at: bson::DateTime,
    deleted_at: Option<bson::DateTime>,
}

impl From<&Task> for TaskDoc {
    fn from(t: &Task) -> Self {
        Self {
            id: buuid(t.id),
            project_id: buuid(t.project_id),
            title: t.title.clone(),
            description: t.description.clone(),
            status: t.status.as_str().to_owned(),
            priority: t.priority.as_str().to_owned(),
            due_at: t.due_at.map(bdt),
            created_at: bdt(t.created_at),
            updated_at: bdt(t.updated_at),
            deleted_at: t.deleted_at.map(bdt),
        }
    }
}

impl TryFrom<TaskDoc> for Task {
    type Error = RepoError;

    fn try_from(d: TaskDoc) -> Result<Self, Self::Error> {
        Ok(Task {
            id: uuid(d.id),
            project_id: uuid(d.project_id),
            title: d.title,
            description: d.description,
            status: parse(&d.status)?,
            priority: parse(&d.priority)?,
            due_at: d.due_at.map(dt),
            created_at: dt(d.created_at),
            updated_at: dt(d.updated_at),
            deleted_at: d.deleted_at.map(dt),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OneTimeTokenDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    user_id: bson::Uuid,
    purpose: String,
    token_hash: String,
    expires_at: bson::DateTime,
    used_at: Option<bson::DateTime>,
    created_at: bson::DateTime,
}

impl From<&OneTimeToken> for OneTimeTokenDoc {
    fn from(t: &OneTimeToken) -> Self {
        Self {
            id: buuid(t.id),
            user_id: buuid(t.user_id),
            purpose: t.purpose.as_str().to_owned(),
            token_hash: t.token_hash.clone(),
            expires_at: bdt(t.expires_at),
            used_at: t.used_at.map(bdt),
            created_at: bdt(t.created_at),
        }
    }
}

impl TryFrom<OneTimeTokenDoc> for OneTimeToken {
    type Error = RepoError;

    fn try_from(d: OneTimeTokenDoc) -> Result<Self, Self::Error> {
        Ok(OneTimeToken {
            id: uuid(d.id),
            user_id: uuid(d.user_id),
            purpose: parse(&d.purpose)?,
            token_hash: d.token_hash,
            expires_at: dt(d.expires_at),
            used_at: d.used_at.map(dt),
            created_at: dt(d.created_at),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JobDoc {
    #[serde(rename = "_id")]
    id: bson::Uuid,
    kind: String,
    payload: String,
    status: String,
    attempts: i64,
    max_attempts: i64,
    run_at: bson::DateTime,
    locked_until: Option<bson::DateTime>,
    last_error: Option<String>,
    created_at: bson::DateTime,
    updated_at: bson::DateTime,
}

impl From<&Job> for JobDoc {
    fn from(j: &Job) -> Self {
        Self {
            id: buuid(j.id),
            kind: j.kind.clone(),
            payload: j.payload.clone(),
            status: j.status.as_str().to_owned(),
            attempts: i64::from(j.attempts),
            max_attempts: i64::from(j.max_attempts),
            run_at: bdt(j.run_at),
            locked_until: j.locked_until.map(bdt),
            last_error: j.last_error.clone(),
            created_at: bdt(j.created_at),
            updated_at: bdt(j.updated_at),
        }
    }
}

impl TryFrom<JobDoc> for Job {
    type Error = RepoError;

    fn try_from(d: JobDoc) -> Result<Self, Self::Error> {
        Ok(Job {
            id: uuid(d.id),
            kind: d.kind,
            payload: d.payload,
            status: parse(&d.status)?,
            attempts: u32::try_from(d.attempts).map_err(RepoError::backend)?,
            max_attempts: u32::try_from(d.max_attempts).map_err(RepoError::backend)?,
            run_at: dt(d.run_at),
            locked_until: d.locked_until.map(dt),
            last_error: d.last_error,
            created_at: dt(d.created_at),
            updated_at: dt(d.updated_at),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IdempotencyDoc {
    #[serde(rename = "_id")]
    key: String,
    fingerprint: String,
    status: Option<i32>,
    content_type: Option<String>,
    body: Option<String>,
    created_at: bson::DateTime,
    expires_at: bson::DateTime,
}

impl From<&IdempotencyRecord> for IdempotencyDoc {
    fn from(r: &IdempotencyRecord) -> Self {
        Self {
            key: r.key.clone(),
            fingerprint: r.fingerprint.clone(),
            status: r.status.map(i32::from),
            content_type: r.content_type.clone(),
            body: r.body.clone(),
            created_at: bdt(r.created_at),
            expires_at: bdt(r.expires_at),
        }
    }
}

impl TryFrom<IdempotencyDoc> for IdempotencyRecord {
    type Error = RepoError;

    fn try_from(d: IdempotencyDoc) -> Result<Self, Self::Error> {
        Ok(IdempotencyRecord {
            key: d.key,
            fingerprint: d.fingerprint,
            status: d
                .status
                .map(u16::try_from)
                .transpose()
                .map_err(RepoError::backend)?,
            content_type: d.content_type,
            body: d.body,
            created_at: dt(d.created_at),
            expires_at: dt(d.expires_at),
        })
    }
}
