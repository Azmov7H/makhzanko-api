//! Versioned API for the rebuild.
//!
//! Everything lives under /api/v1 and is client-agnostic: a bearer token works
//! for the desktop and mobile clients, the web app's httpOnly cookie is
//! accepted as well, and nothing here assumes a browser.
//!
//! The v1 endpoints take their own state (a PostgreSQL pool and the config) so
//! they do not depend on the MongoDB handle the legacy routes need. That is
//! what lets the auth flow be tested end to end against a real database.

use std::sync::Arc;

use axum::Router;
use sqlx::PgPool;

use crate::AppConfig;

pub mod accounting;
pub mod audits;
pub mod auth;
pub mod customers;
pub mod extract;
pub mod inventory;
pub mod movements;
pub mod purchases;
pub mod returns;
pub mod reports;
pub mod sales;
pub mod expenses;
pub mod installments;
pub mod suppliers;
pub mod treasury;
pub mod tenant;
pub mod users;

#[derive(Clone)]
pub struct V1State {
    pub pg: PgPool,
    pub config: Arc<AppConfig>,
}

/// Routes for the rebuilt API, with their state already provided.
pub fn routes<S>(pg: PgPool, config: Arc<AppConfig>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let state = V1State { pg, config };
    Router::new()
        .merge(auth::routes())
        .merge(users::routes())
        .merge(inventory::routes())
        .merge(movements::routes())
        .merge(customers::routes())
        .merge(sales::routes())
        .merge(expenses::routes())
        .merge(installments::routes())
        .merge(purchases::routes())
        .merge(returns::routes())
        .merge(suppliers::routes())
        .merge(treasury::routes())
        .merge(accounting::routes())
        .merge(audits::routes())
        .merge(reports::routes())
        .merge(tenant::routes())
        .with_state(state)
}
