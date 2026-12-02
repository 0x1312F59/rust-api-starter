//! Route modules. Each handler carries a `#[utoipa::path]` attribute and is
//! registered with `routes!`, so a route cannot exist without its OpenAPI
//! entry (and vice versa).

pub mod account;
pub mod auth;
pub mod health;
pub mod projects;
pub mod tasks;
pub mod users;
// xtask:route-modules

use utoipa_axum::router::OpenApiRouter;

use crate::state::AppState;

/// Versioned business API, mounted under `/api/v1`.
pub fn api_v1() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(auth::router())
        .merge(account::router())
        .merge(users::router())
        .merge(projects::router())
        .merge(tasks::router())
    // xtask:route-merge
}

/// Shorthand for the problem+json content type used in `responses(...)`.
pub(crate) const PROBLEM: &str = "application/problem+json";
