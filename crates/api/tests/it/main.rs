//! End-to-end tests: a real server on a random port, real HTTP requests.
//!
//! The backend comes from `TEST_DATABASE_URL`; without it every test gets a
//! fresh SQLite file. `make test-all` runs this suite against PostgreSQL,
//! MySQL, MariaDB, SQLite, MongoDB and the in-memory store.

#![allow(clippy::unwrap_used)]

mod account;
mod auth;
mod common;
mod docs;
mod health;
mod idempotency;
mod ops;
mod projects;
mod security;
mod tasks;
mod users;

// xtask:test-modules
