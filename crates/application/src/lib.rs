//! Application layer: use cases built on the domain repository ports.
//!
//! Services enforce authorization (who may touch what) and business rules,
//! and are agnostic of both HTTP and the storage backend.

pub mod account;
pub mod actor;
pub mod auth;
pub mod error;
pub mod jobs;
pub mod mail;
pub mod projects;
pub mod tasks;
pub mod users;
// xtask:app-modules

use domain::Repos;

pub use account::{AccountConfig, AccountService, Session};
pub use actor::Actor;
pub use auth::{AuthConfig, AuthService, Claims, ClientMeta, TokenPair};
pub use error::{ServiceError, ServiceResult};
pub use jobs::{JobHandler, JobQueue, JobRunner, WorkerConfig};
pub use mail::{EmailMessage, Mailer};
pub use projects::{NewProject, ProjectPatch, ProjectService};
pub use tasks::{NewTask, TaskPatch, TaskService};
pub use users::{NewUser, UserPatch, UserService};
// xtask:app-exports

/// Every service, sharing one set of repositories.
#[derive(Clone)]
pub struct Services {
    pub repos: Repos,
    pub auth: AuthService,
    pub account: AccountService,
    pub jobs: JobQueue,
    pub users: UserService,
    pub projects: ProjectService,
    pub tasks: TaskService,
    // xtask:services-fields
}

impl Services {
    pub fn new(repos: Repos, auth: AuthConfig, account: AccountConfig) -> ServiceResult<Self> {
        let jobs = JobQueue::new(repos.clone());
        Ok(Self {
            auth: AuthService::new(repos.clone(), auth)?,
            account: AccountService::new(repos.clone(), jobs.clone(), account),
            jobs,
            users: UserService::new(repos.clone()),
            projects: ProjectService::new(repos.clone()),
            tasks: TaskService::new(repos.clone()),
            // xtask:services-init
            repos,
        })
    }
}

/// Trims `value` and rejects it when empty or longer than `max` characters.
pub(crate) fn required_text(field: &str, value: &str, max: usize) -> ServiceResult<String> {
    let v = value.trim();
    if v.is_empty() {
        return Err(ServiceError::Validation(format!(
            "{field} must not be empty"
        )));
    }
    if v.chars().count() > max {
        return Err(ServiceError::Validation(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(v.to_owned())
}

/// Like [`required_text`] for optional fields; blank becomes `None`.
pub(crate) fn optional_text(
    field: &str,
    value: Option<&str>,
    max: usize,
) -> ServiceResult<Option<String>> {
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) => required_text(field, v, max).map(Some),
    }
}
