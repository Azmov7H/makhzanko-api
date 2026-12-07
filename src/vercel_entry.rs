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
    pg::migrate(&pool)
        .await
        .map_err(|error| Error::from(format!("migration failed: {error}")))?;

    let app = ServiceBuilder::new()
        .layer(VercelLayer::new())
        .service(router(pool, config));

    run(app).await
}

/// The function's router.
///
/// `v1::routes` already carries the `/api/v1` prefix on every route, so the
/// router is merged rather than nested: nesting would serve
/// `/api/v1/api/v1/...` and 404 the paths the web app and the tests use.
pub fn router(pool: sqlx::PgPool, config: Arc<AppConfig>) -> Router {
    Router::new().merge(v1::routes(pool, config))
}
