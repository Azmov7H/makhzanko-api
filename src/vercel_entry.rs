//! The Vercel function entry point, kept in the library so both the `vercel`
//! binary and the default binary can serve the function.
//!
//! Only the PostgreSQL-backed `/api/v1` routes are mounted here. The legacy
//! MongoDB routes stay on the old server until they are retired.

use std::sync::Arc;

use axum::Router;
use tower::ServiceBuilder;
use vercel_runtime::{axum::VercelLayer, run, Error};

use crate::{pg, v1, AppConfig};

pub async fn run_vercel() -> Result<(), Error> {
    let config = Arc::new(
        AppConfig::from_env_pg_only().map_err(|error| Error::from(error.to_string()))?,
    );

    let url = config
        .postgres_url
        .clone()
        .ok_or_else(|| Error::from("POSTGRES_URL is not set"))?;

    let pool = pg::connect(&url, 5)
        .await
        .map_err(|error| Error::from(format!("postgres connection failed: {error}")))?;
    // A preview deployment shares the production database with production, so
    // only a production deployment may move the schema. A preview that applied
    // a migration the production build does not carry stops that build from
    // starting at all, because sqlx refuses to run when an applied migration is
    // missing from the binary.
    if migrations_allowed(std::env::var("VERCEL_ENV").ok().as_deref()) {
        pg::migrate(&pool)
            .await
            .map_err(|error| Error::from(format!("migration failed: {error}")))?;
    }

    let app = ServiceBuilder::new()
        .layer(VercelLayer::new())
        .service(router(pool, config));

    run(app).await
}

/// Whether this process may move the database schema.
///
/// Production and a local run (no `VERCEL_ENV` at all) may migrate. A preview
/// or development deployment must not: they share the production database, and
/// a schema ahead of the deployed build is a build that cannot start.
pub fn migrations_allowed(vercel_env: Option<&str>) -> bool {
    match vercel_env {
        Some("production") => true,
        None => true,
        Some(_) => false,
    }
}

/// The function's router.
///
/// `v1::routes` already carries the `/api/v1` prefix on every route, so the
/// router is merged rather than nested: nesting would serve
/// `/api/v1/api/v1/...` and 404 the paths the web app and the tests use.
pub fn router(pool: sqlx::PgPool, config: Arc<AppConfig>) -> Router {
    Router::new().merge(v1::routes(pool, config))
}

#[cfg(test)]
mod tests {
    use super::migrations_allowed;

    #[test]
    fn only_production_and_local_runs_may_migrate() {
        assert!(migrations_allowed(Some("production")));
        assert!(migrations_allowed(None), "a local run has no VERCEL_ENV");
        assert!(!migrations_allowed(Some("preview")));
        assert!(!migrations_allowed(Some("development")));
    }
}
