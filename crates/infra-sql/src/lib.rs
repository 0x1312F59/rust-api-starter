//! SQL backend for PostgreSQL, MySQL/MariaDB and SQLite.
//!
//! One implementation serves all three dialects through SeaORM; the driver is
//! picked from the connection URL at runtime. Each dialect is a cargo feature
//! (`postgres`, `mysql`, `sqlite`) so a production build can include only the
//! driver it needs.

mod convert;
mod entities;
mod repos;
mod system;
// xtask:sql-modules

use std::{sync::Arc, time::Duration};

use domain::{RepoError, Repos};
use migration::{Migrator, MigratorTrait};
use sea_orm::{ConnectOptions, DatabaseConnection, DbBackend, DbErr, SqlErr};

/// Connection settings for [`SqlStore::connect`].
#[derive(Debug, Clone)]
pub struct SqlOptions {
    pub max_connections: u32,
    pub connect_timeout: Duration,
}

impl Default for SqlOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            connect_timeout: Duration::from_secs(5),
        }
    }
}

/// A SeaORM connection pool implementing every repository port.
#[derive(Clone)]
pub struct SqlStore {
    db: DatabaseConnection,
}

impl SqlStore {
    pub async fn connect(url: &str, opts: &SqlOptions) -> Result<Self, RepoError> {
        let mut options = ConnectOptions::new(url.to_owned());
        options
            .max_connections(opts.max_connections)
            .min_connections(1)
            .connect_timeout(opts.connect_timeout)
            .acquire_timeout(opts.connect_timeout)
            .sqlx_logging(false);
        // Every connection to `sqlite::memory:` is its own empty database, so
        // an in-memory SQLite pool must be a single connection.
        if url.contains(":memory:") || url.contains("mode=memory") {
            options
                .max_connections(1)
                .idle_timeout(None)
                .max_lifetime(None);
        }
        let db = sea_orm::Database::connect(options)
            .await
            .map_err(|e| RepoError::Backend(format!("connect: {e}")))?;
        Ok(Self { db })
    }

    /// Applies pending migrations.
    pub async fn migrate_up(&self) -> Result<(), RepoError> {
        Migrator::up(&self.db, None).await.map_err(map_err)
    }

    /// Rolls back the last `steps` migrations.
    pub async fn migrate_down(&self, steps: u32) -> Result<(), RepoError> {
        Migrator::down(&self.db, Some(steps)).await.map_err(map_err)
    }

    /// Drops everything and re-applies all migrations.
    pub async fn migrate_fresh(&self) -> Result<(), RepoError> {
        Migrator::fresh(&self.db).await.map_err(map_err)
    }

    /// Returns `(migration name, applied?)` for every known migration.
    pub async fn migration_status(&self) -> Result<Vec<(String, bool)>, RepoError> {
        let applied: Vec<String> = Migrator::get_applied_migrations(&self.db)
            .await
            .map_err(map_err)?
            .iter()
            .map(|m| m.name().to_owned())
            .collect();
        Ok(Migrator::migrations()
            .iter()
            .map(|m| {
                let name = m.name().to_owned();
                let done = applied.contains(&name);
                (name, done)
            })
            .collect())
    }

    pub fn backend_name(&self) -> &'static str {
        match self.db.get_database_backend() {
            DbBackend::Postgres => "postgres",
            DbBackend::MySql => "mysql",
            DbBackend::Sqlite => "sqlite",
            _ => "sql",
        }
    }

    pub fn into_repos(self) -> Repos {
        Repos::from_single(Arc::new(self))
    }
}

/// Maps SeaORM errors onto domain errors. SeaORM already normalises the
/// unique-violation codes of each driver into [`SqlErr`].
pub(crate) fn map_err(err: DbErr) -> RepoError {
    match err.sql_err() {
        Some(SqlErr::UniqueConstraintViolation(msg)) => RepoError::Conflict(msg),
        _ => RepoError::Backend(err.to_string()),
    }
}
