//! Vercel entry point: the v1 API as one Rust function.
//!
//! Only the PostgreSQL-backed `/api/v1` routes are mounted here. The legacy
//! MongoDB routes stay on the old server until they are retired.

use std::sync::Arc;

use axum::Router;
use makhzanko_api::{pg, v1, AppConfig};
use tower::ServiceBuilder;
use vercel_runtime::{axum::VercelLayer, run, Error};

#[tokio::main]
async fn main() -> Result<(), Error> {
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

    let app = Router::new().nest("/api/v1", v1::routes(pool, config));

    let app = ServiceBuilder::new().layer(VercelLayer::new()).service(app);

    run(app).await
}
