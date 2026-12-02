use domain::{Page, PageRequest, Repos, Role, User, time};
use uuid::Uuid;

use crate::{Actor, ServiceError, ServiceResult};

/// Input for creating a user outside of self-registration (CLI, seeding).
#[derive(Debug, Clone)]
pub struct NewUser {
    pub email: String,
    pub password: String,
    pub name: String,
    pub role: Role,
}

/// Admin-only changes to a user. `None` leaves a field unchanged.
#[derive(Debug, Clone, Default)]
pub struct UserPatch {
    pub name: Option<String>,
    pub role: Option<Role>,
    pub is_active: Option<bool>,
}

#[derive(Clone)]
pub struct UserService {
    repos: Repos,
}

impl UserService {
    pub fn new(repos: Repos) -> Self {
        Self { repos }
    }

    pub async fn list(&self, actor: &Actor, page: &PageRequest) -> ServiceResult<Page<User>> {
        actor.require_admin()?;
        Ok(self.repos.users.list(page).await?)
    }

    /// Admins can read anyone; users can read themselves.
    pub async fn get(&self, actor: &Actor, id: Uuid) -> ServiceResult<User> {
        if !actor.can_access(id) {
            return Err(ServiceError::NotFound("user"));
        }
        self.repos
            .users
            .find_by_id(id)
            .await?
            .ok_or(ServiceError::NotFound("user"))
    }

    pub async fn update(&self, actor: &Actor, id: Uuid, patch: UserPatch) -> ServiceResult<User> {
        actor.require_admin()?;
        // Guard against an admin locking themselves (or the last admin) out.
        if id == actor.id && (patch.role == Some(Role::User) || patch.is_active == Some(false)) {
            return Err(ServiceError::Conflict(
                "you cannot demote or deactivate your own account".into(),
            ));
        }
        let mut user = self
            .repos
            .users
            .find_by_id(id)
            .await?
            .ok_or(ServiceError::NotFound("user"))?;

        if let Some(name) = patch.name.as_deref() {
            user.name = crate::required_text("name", name, 100)?;
        }
        if let Some(role) = patch.role {
            user.role = role;
        }
        let deactivated = patch.is_active == Some(false) && user.is_active;
        if let Some(active) = patch.is_active {
            user.is_active = active;
        }
        user.updated_at = time::now();
        self.repos.users.update(&user).await?;

        if deactivated {
            self.repos
                .tokens
                .revoke_all_for_user(user.id, None, user.updated_at)
                .await?;
        }
        Ok(user)
    }
}
