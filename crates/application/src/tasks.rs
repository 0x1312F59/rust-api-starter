use chrono::{DateTime, Utc};
use domain::{Page, PageRequest, Repos, Task, TaskFilter, TaskPriority, TaskStatus, new_id, time};
use uuid::Uuid;

use crate::{Actor, ProjectService, ServiceError, ServiceResult, optional_text, required_text};

pub const TITLE_MAX: usize = 200;
pub const DESCRIPTION_MAX: usize = 5000;

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub title: String,
    pub description: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub due_at: Option<DateTime<Utc>>,
}

/// Partial update. For nullable fields, `Some(None)` clears the value.
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub due_at: Option<Option<DateTime<Utc>>>,
}

/// Tasks always live inside a project; access to a task is access to its
/// project.
#[derive(Clone)]
pub struct TaskService {
    repos: Repos,
    projects: ProjectService,
}

impl TaskService {
    pub fn new(repos: Repos) -> Self {
        Self {
            projects: ProjectService::new(repos.clone()),
            repos,
        }
    }

    pub async fn create(
        &self,
        actor: &Actor,
        project_id: Uuid,
        input: NewTask,
    ) -> ServiceResult<Task> {
        let project = self.projects.get(actor, project_id).await?;
        let now = time::now();
        let task = Task {
            id: new_id(),
            project_id: project.id,
            title: required_text("title", &input.title, TITLE_MAX)?,
            description: optional_text(
                "description",
                input.description.as_deref(),
                DESCRIPTION_MAX,
            )?,
            status: input.status.unwrap_or(TaskStatus::Todo),
            priority: input.priority.unwrap_or(TaskPriority::Medium),
            due_at: input.due_at.map(time::truncate),
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        self.repos.tasks.create(&task).await?;
        Ok(task)
    }

    pub async fn list(
        &self,
        actor: &Actor,
        project_id: Uuid,
        filter: &TaskFilter,
        page: &PageRequest,
    ) -> ServiceResult<Page<Task>> {
        let project = self.projects.get(actor, project_id).await?;
        Ok(self.repos.tasks.list(project.id, filter, page).await?)
    }

    pub async fn get(&self, actor: &Actor, project_id: Uuid, task_id: Uuid) -> ServiceResult<Task> {
        let project = self.projects.get(actor, project_id).await?;
        self.repos
            .tasks
            .find(task_id)
            .await?
            .filter(|t| t.project_id == project.id)
            .ok_or(ServiceError::NotFound("task"))
    }

    pub async fn update(
        &self,
        actor: &Actor,
        project_id: Uuid,
        task_id: Uuid,
        patch: TaskPatch,
    ) -> ServiceResult<Task> {
        let mut task = self.get(actor, project_id, task_id).await?;
        if let Some(title) = patch.title.as_deref() {
            task.title = required_text("title", title, TITLE_MAX)?;
        }
        if let Some(description) = patch.description {
            task.description =
                optional_text("description", description.as_deref(), DESCRIPTION_MAX)?;
        }
        if let Some(status) = patch.status {
            task.status = status;
        }
        if let Some(priority) = patch.priority {
            task.priority = priority;
        }
        if let Some(due_at) = patch.due_at {
            task.due_at = due_at.map(time::truncate);
        }
        task.updated_at = time::now();
        self.repos.tasks.update(&task).await?;
        Ok(task)
    }

    pub async fn delete(
        &self,
        actor: &Actor,
        project_id: Uuid,
        task_id: Uuid,
    ) -> ServiceResult<()> {
        let task = self.get(actor, project_id, task_id).await?;
        self.repos.tasks.soft_delete(task.id, time::now()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewProject;
    use domain::Role;
    use infra_memory::MemoryStore;

    #[tokio::test]
    async fn deleting_a_project_hides_its_tasks() {
        let repos = MemoryStore::repos();
        let projects = ProjectService::new(repos.clone());
        let tasks = TaskService::new(repos);
        let me = Actor {
            id: new_id(),
            role: Role::User,
        };

        let p = projects
            .create(
                &me,
                NewProject {
                    name: "P".into(),
                    description: None,
                },
            )
            .await
            .unwrap();
        let t = tasks
            .create(
                &me,
                p.id,
                NewTask {
                    title: "T".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(t.status, TaskStatus::Todo);
        assert_eq!(t.priority, TaskPriority::Medium);

        projects.delete(&me, p.id).await.unwrap();
        assert!(matches!(
            tasks.get(&me, p.id, t.id).await,
            Err(ServiceError::NotFound("project"))
        ));
    }

    #[tokio::test]
    async fn task_must_belong_to_the_path_project() {
        let repos = MemoryStore::repos();
        let projects = ProjectService::new(repos.clone());
        let tasks = TaskService::new(repos);
        let me = Actor {
            id: new_id(),
            role: Role::User,
        };

        let a = projects
            .create(
                &me,
                NewProject {
                    name: "A".into(),
                    description: None,
                },
            )
            .await
            .unwrap();
        let b = projects
            .create(
                &me,
                NewProject {
                    name: "B".into(),
                    description: None,
                },
            )
            .await
            .unwrap();
        let t = tasks
            .create(
                &me,
                a.id,
                NewTask {
                    title: "T".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            tasks.get(&me, b.id, t.id).await,
            Err(ServiceError::NotFound("task"))
        ));
    }
}
