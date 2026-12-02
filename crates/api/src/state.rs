use std::sync::Arc;

use application::{JobRunner, Services};

use crate::{bootstrap::Store, config::Config};

/// Shared state handed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub services: Services,
    pub config: Arc<Config>,
    /// Background job worker. `app serve` runs it when
    /// `jobs.embedded_worker` is set; `app worker` runs only this.
    pub worker: JobRunner,
}

impl AppState {
    /// Connects the configured backend, applies migrations when
    /// `database.auto_migrate` is set, and wires the services.
    pub async fn from_config(config: Config) -> anyhow::Result<Self> {
        let store = Store::connect(&config.database).await?;
        tracing::info!(backend = store.backend(), "database connected");
        if config.database.auto_migrate {
            store.migrate_up().await?;
            tracing::info!("migrations applied");
        }
        Self::with_store(config, &store)
    }

    pub fn with_store(config: Config, store: &Store) -> anyhow::Result<Self> {
        let repos = store.repos();
        let services = Services::new(repos.clone(), config.auth_config(), config.account_config())?;
        let mailer = crate::mail::build(&config.mail)?;
        let worker = JobRunner::with_defaults(repos, config.worker_config(), mailer);
        Ok(Self {
            services,
            config: Arc::new(config),
            worker,
        })
    }
}
