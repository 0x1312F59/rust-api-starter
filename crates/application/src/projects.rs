use domain::{Page, PageRequest, Project, ProjectFilter, Repos, new_id, time};
use uuid::Uuid;

use crate::{Actor, ServiceError, ServiceResult, optional_text, required_text};

pub const NAME_MAX: usize = 120;
pub const DESCRIPTION_MAX: usize = 2000;

#[derive(Debug, Clone, Default)]
pub struct NewProject {
    pub name: String,
    pub description: Option<String>,
}

/// Partial update. For `description`, `Some(None)` clears the field.
#[derive(Debug, Clone, Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
}

#[derive(Clone)]
pub struct ProjectService {
    repos: Repos,
}

impl ProjectService {
    pub fn new(repos: Repos) -> Self {
        Self { repos }
    }

    pub async fn create(&self, actor: &Actor, input: NewProject) -> ServiceResult<Project> {
        let now = time::now();
        let project = Project {
            id: new_id(),
            owner_id: actor.id,
            name: required_text("name", &input.name, NAME_MAX)?,
            description: optional_text(
                "description",
                input.description.as_deref(),
                DESCRIPTION_MAX,
            )?,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        self.repos.projects.create(&project).await?;
        Ok(project)
    }

    /// Lists the caller's own projects.
    pub async fn list(
        &self,
        actor: &Actor,
        filter: &ProjectFilter,
        page: &PageRequest,
    ) -> ServiceResult<Page<Project>> {
        Ok(self.repos.projects.list(actor.id, filter, page).await?)
    }

    /// Loads a project the caller may access. Projects of other users are
    /// reported as missing so their existence is not leaked.
    pub async fn get(&self, actor: &Actor, id: Uuid) -> ServiceResult<Project> {
        self.repos
            .projects
            .find(id)
            .await?
            .filter(|p| actor.can_access(p.owner_id))
            .ok_or(ServiceError::NotFound("project"))
    }

    pub async fn update(
        &self,
        actor: &Actor,
        id: Uuid,
        patch: ProjectPatch,
    ) -> ServiceResult<Project> {
        let mut project = self.get(actor, id).await?;
        if let Some(name) = patch.name.as_deref() {
            project.name = required_text("name", name, NAME_MAX)?;
        }
        if let Some(description) = patch.description {
            project.description =
                optional_text("description", description.as_deref(), DESCRIPTION_MAX)?;
        }
        project.updated_at = time::now();
        self.repos.projects.update(&project).await?;
        Ok(project)
    }

    /// Soft-deletes the project together with its tasks.
    pub async fn delete(&self, actor: &Actor, id: Uuid) -> ServiceResult<()> {
        let project = self.get(actor, id).await?;
        self.repos
            .projects
            .soft_delete(project.id, time::now())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::Role;
    use infra_memory::MemoryStore;

    fn actor(role: Role) -> Actor {
        Actor { id: new_id(), role }
    }

    #[tokio::test]
    async fn other_users_cannot_see_a_project_but_admins_can() {
        let svc = ProjectService::new(MemoryStore::repos());
        let owner = actor(Role::User);
        let p = svc
            .create(
                &owner,
                NewProject {
                    name: " Demo ".into(),
                    description: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(p.name, "Demo");

        let stranger = actor(Role::User);
        assert!(matches!(
            svc.get(&stranger, p.id).await,
            Err(ServiceError::NotFound("project"))
        ));
        assert!(svc.get(&actor(Role::Admin), p.id).await.is_ok());
    }

    #[tokio::test]
    async fn patch_can_clear_description() {
        let svc = ProjectService::new(MemoryStore::repos());
        let owner = actor(Role::User);
        let p = svc
            .create(
                &owner,
                NewProject {
                    name: "A".into(),
                    description: Some("d".into()),
                },
            )
            .await
            .unwrap();
        let p = svc
            .update(
                &owner,
                p.id,
                ProjectPatch {
                    name: None,
                    description: Some(None),
                },
            )
            .await
            .unwrap();
        assert_eq!(p.description, None);
    }

    #[tokio::test]
    async fn blank_name_is_rejected() {
        let svc = ProjectService::new(MemoryStore::repos());
        let err = svc
            .create(
                &actor(Role::User),
                NewProject {
                    name: "   ".into(),
                    description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ServiceError::Validation(_)));
    }
}
