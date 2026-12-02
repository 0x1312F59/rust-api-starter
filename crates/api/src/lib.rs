//! HTTP layer of the starter: configuration, backend bootstrap, Axum router,
//! middleware and the OpenAPI document.

pub mod app;
pub mod bootstrap;
pub mod config;
pub mod docs;
pub mod dto;
pub mod error;
pub mod extract;
pub mod middleware;
pub mod routes;
pub mod state;
pub mod telemetry;

pub use app::{router, serve};
pub use config::Config;
pub use state::AppState;
