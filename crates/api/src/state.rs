use std::sync::Arc;

use application::Services;

use crate::{bootstrap::Store, config::Config};

/// Shared state handed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub services: Services,
    pub config: Arc<Config>,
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
        let services = Services::new(store.repos(), config.auth_config())?;
        Ok(Self {
            services,
            config: Arc::new(config),
        })
    }
}
