//! Picks and connects the storage backend from the `DATABASE_URL` scheme.

use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use domain::Repos;
use infra_memory::MemoryStore;

use crate::config::DatabaseConfig;

/// A connected storage backend.
pub enum Store {
    Memory(Arc<MemoryStore>),
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
    Sql(infra_sql::SqlStore),
    #[cfg(feature = "mongo")]
    Mongo(infra_mongo::MongoStore),
}

/// Backend families recognised from the URL scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Memory,
    Postgres,
    MySql,
    Sqlite,
    Mongo,
}

impl Backend {
    pub fn from_url(url: &str) -> anyhow::Result<Self> {
        let scheme = url
            .split_once(':')
            .map(|(s, _)| s.to_ascii_lowercase())
            .ok_or_else(|| anyhow!("database url has no scheme: expected e.g. postgres://..."))?;
        Ok(match scheme.as_str() {
            "memory" => Self::Memory,
            "postgres" | "postgresql" => Self::Postgres,
            "mysql" | "mariadb" => Self::MySql,
            "sqlite" => Self::Sqlite,
            "mongodb" | "mongodb+srv" => Self::Mongo,
            other => bail!(
                "unsupported database scheme `{other}` (supported: postgres, mysql, mariadb, sqlite, mongodb, memory)"
            ),
        })
    }

    fn feature(self) -> &'static str {
        match self {
            Self::Memory => "",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
            Self::Sqlite => "sqlite",
            Self::Mongo => "mongo",
        }
    }

    fn compiled_in(self) -> bool {
        match self {
            Self::Memory => true,
            Self::Postgres => cfg!(feature = "postgres"),
            Self::MySql => cfg!(feature = "mysql"),
            Self::Sqlite => cfg!(feature = "sqlite"),
            Self::Mongo => cfg!(feature = "mongo"),
        }
    }
}

impl Store {
    pub async fn connect(cfg: &DatabaseConfig) -> anyhow::Result<Self> {
        let backend = Backend::from_url(&cfg.url)?;
        if !backend.compiled_in() {
            bail!(
                "DATABASE_URL selects `{0}` but this binary was built without it; rebuild with `--features {0}`",
                backend.feature()
            );
        }
        match backend {
            Backend::Memory => Ok(Self::Memory(Arc::new(MemoryStore::new()))),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Backend::Postgres | Backend::MySql | Backend::Sqlite => {
                // sqlx speaks to MariaDB through its MySQL driver.
                let url = match cfg.url.strip_prefix("mariadb://") {
                    Some(rest) => format!("mysql://{rest}"),
                    None => cfg.url.clone(),
                };
                let opts = infra_sql::SqlOptions {
                    max_connections: cfg.max_connections,
                    connect_timeout: std::time::Duration::from_secs(cfg.connect_timeout_secs),
                };
                let store = infra_sql::SqlStore::connect(&url, &opts)
                    .await
                    .context("connecting to SQL database")?;
                Ok(Self::Sql(store))
            }
            #[cfg(feature = "mongo")]
            Backend::Mongo => {
                let store = infra_mongo::MongoStore::connect(&cfg.url, cfg.max_connections)
                    .await
                    .context("connecting to MongoDB")?;
                Ok(Self::Mongo(store))
            }
            #[allow(unreachable_patterns)]
            _ => unreachable!("compiled_in() guards every backend"),
        }
    }

    pub fn backend(&self) -> &'static str {
        match self {
            Self::Memory(_) => "memory",
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => s.backend_name(),
            #[cfg(feature = "mongo")]
            Self::Mongo(_) => "mongodb",
        }
    }

    pub fn repos(&self) -> Repos {
        match self {
            Self::Memory(m) => Repos::from_single(m.clone()),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => s.clone().into_repos(),
            #[cfg(feature = "mongo")]
            Self::Mongo(m) => m.clone().into_repos(),
        }
    }

    /// Applies migrations (SQL) or creates indexes (MongoDB).
    pub async fn migrate_up(&self) -> anyhow::Result<()> {
        match self {
            Self::Memory(_) => Ok(()),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => Ok(s.migrate_up().await?),
            #[cfg(feature = "mongo")]
            Self::Mongo(m) => Ok(m.ensure_indexes().await?),
        }
    }

    /// Rolls back `steps` migrations. SQL only.
    pub async fn migrate_down(&self, steps: u32) -> anyhow::Result<()> {
        match self {
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => Ok(s.migrate_down(steps).await?),
            _ => bail!("`migrate down` only applies to SQL backends (steps: {steps})"),
        }
    }

    /// Drops all data and recreates the schema.
    pub async fn migrate_fresh(&self) -> anyhow::Result<()> {
        match self {
            Self::Memory(_) => Ok(()),
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => Ok(s.migrate_fresh().await?),
            #[cfg(feature = "mongo")]
            Self::Mongo(m) => Ok(m.reset().await?),
        }
    }

    /// `(migration, applied?)` pairs. Empty for schemaless backends.
    pub async fn migration_status(&self) -> anyhow::Result<Vec<(String, bool)>> {
        match self {
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
            Self::Sql(s) => Ok(s.migration_status().await?),
            _ => Ok(vec![]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_detection() {
        assert_eq!(
            Backend::from_url("postgres://x").unwrap(),
            Backend::Postgres
        );
        assert_eq!(
            Backend::from_url("postgresql://x").unwrap(),
            Backend::Postgres
        );
        assert_eq!(Backend::from_url("mariadb://x").unwrap(), Backend::MySql);
        assert_eq!(
            Backend::from_url("sqlite::memory:").unwrap(),
            Backend::Sqlite
        );
        assert_eq!(
            Backend::from_url("mongodb+srv://x").unwrap(),
            Backend::Mongo
        );
        assert_eq!(Backend::from_url("memory://").unwrap(), Backend::Memory);
        assert!(Backend::from_url("oracle://x").is_err());
        assert!(Backend::from_url("no-scheme").is_err());
    }
}
