use std::sync::Arc;

use makhzanko_api::{routes, AppConfig, AppState, Database};

#[tokio::main]
async fn main() {
    // On Vercel the same crate is the serverless function. Whichever binary the
    // builder runs, VERCEL is set, so hand off to the function entry point.
    if std::env::var("VERCEL").is_ok() {
        if let Err(error) = makhzanko_api::vercel_entry::run_vercel().await {
            eprintln!("vercel function failed: {error}");
            std::process::exit(1);
        }
        return;
    }

    // Load config
    dotenvy::dotenv().ok();
    let config = AppConfig::from_env().expect("Failed to load config");

    // The rebuilt stack refuses to run on a forgeable secret. The MongoDB-era
    // deployment may still be on the old placeholder, so it only gets a warning
    // until the new stack is deployed with a real JWT_SECRET.
    if config.postgres_url.is_some()
        && !makhzanko_api::config::is_strong_jwt_secret(&config.jwt_secret)
    {
        panic!(
            "JWT_SECRET must be set to a secret of at least {} characters before the PostgreSQL stack runs",
            makhzanko_api::config::MIN_JWT_SECRET_LEN
        );
    }

    // Initialize tracing
    let tracing_builder = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "makhzanko_api=debug,tower_http=debug".into()),
        );

    if config.is_production() {
        tracing_builder.json().init();
    } else {
        tracing_builder.init();
    }

    if !makhzanko_api::config::is_strong_jwt_secret(&config.jwt_secret) {
        tracing::warn!(
            "JWT_SECRET is the legacy placeholder: tokens are forgeable. Set a real secret before the rebuilt stack is deployed."
        );
    }

    let config = Arc::new(config);

    // Connect to database
    let db = Database::connect(&config.database_url, config.database_max_conns)
        .await
        .expect("Failed to connect to database");

    // Initialize indexes
    db.init_indexes().await.expect("Failed to initialize MongoDB indexes");

    tracing::info!(max_connections = config.database_max_conns, "Connected to database and initialized indexes");

    // PostgreSQL is optional until the rebuild is deployed.
    let pg = match &config.postgres_url {
        Some(url) => {
            let pool = makhzanko_api::pg::connect(url, 10)
                .await
                .expect("Failed to connect to PostgreSQL");
            makhzanko_api::pg::migrate(&pool)
                .await
                .expect("Failed to apply PostgreSQL migrations");
            tracing::info!("Connected to PostgreSQL and applied migrations");
            Some(pool)
        }
        None => None,
    };

    let state = AppState {
        db,
        config: config.clone(),
        pg,
    };

    // Build router
    let app = routes::create_router(state);

    // Start server
    let addr = format!("0.0.0.0:{}", config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("Failed to bind to address");

    tracing::info!("🚀 Makhzanko API server running on http://{}", addr);

    axum::serve(listener, app)
        .await
        .expect("Server failed");
}
