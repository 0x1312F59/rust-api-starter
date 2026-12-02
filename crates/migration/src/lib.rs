//! Schema migrations shared by PostgreSQL, MySQL/MariaDB and SQLite.
//!
//! Written with the sea-query schema builder instead of raw SQL so one
//! migration produces the right DDL for each dialect. The few places where
//! dialects genuinely differ (timestamp precision) are handled in [`common`].

pub use sea_orm_migration::prelude::*;

mod common;
mod m20261201_000001_create_users;
mod m20261201_000002_create_projects_tasks;
mod m20261202_000003_accounts_jobs_idempotency;
// xtask:migration-modules

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261201_000001_create_users::Migration),
            Box::new(m20261201_000002_create_projects_tasks::Migration),
            Box::new(m20261202_000003_accounts_jobs_idempotency::Migration),
            // xtask:migrations
        ]
    }
}
