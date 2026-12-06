//! PostgreSQL access for the rebuild.
//!
//! The API still serves from MongoDB, so nothing here is wired into the router
//! yet. This is the foundation every later increment builds on: one pool, and
//! migrations applied from the `migrations/` directory at startup or by a test.

use sqlx::postgres::{PgPool, PgPoolOptions};

/// Open a pool against `database_url`.
pub async fn connect(database_url: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(database_url)
        .await
}

/// Apply every migration in `migrations/`. Safe to run on every start: sqlx
/// records what has already been applied.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations/pg").run(pool).await
}
