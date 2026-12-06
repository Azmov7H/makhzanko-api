use std::sync::Arc;

use makhzanko_api::{routes, AppConfig, AppState, Database};

#[tokio::main]
async fn main() {
    // Load config
    dotenvy::dotenv().ok();
    let config = AppConfig::from_env().expect("Failed to load config");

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

    let config = Arc::new(config);

    // Connect to database
    let db = Database::connect(&config.database_url, config.database_max_conns)
        .await
        .expect("Failed to connect to database");

    // Initialize indexes
    db.init_indexes().await.expect("Failed to initialize MongoDB indexes");

    tracing::info!(max_connections = config.database_max_conns, "Connected to database and initialized indexes");

    let state = AppState {
        db,
        config: config.clone(),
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
