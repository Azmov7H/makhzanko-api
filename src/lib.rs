//! Makhzanko API library.
//!
//! The crate is a library plus thin binaries so that integration tests, the
//! local server and (later) the Vercel function all share one router.

use std::sync::Arc;

pub mod auth;
pub mod config;
pub mod db;
pub mod errors;
pub mod middleware;
pub mod models;
pub mod pg;
pub mod routes;
pub mod v1;
pub mod vercel_entry;

pub use config::AppConfig;
pub use db::Database;

/// Shared application state passed to all handlers
#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub config: Arc<AppConfig>,
    /// PostgreSQL pool for the rebuilt endpoints. `None` while the deployment
    /// still points at MongoDB only.
    pub pg: Option<sqlx::PgPool>,
}
