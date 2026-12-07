//! The Vercel function must serve the same paths the tests and the web app use.
//!
//! `v1::routes` already prefixes every route with `/api/v1`. The function used
//! to nest that router under `/api/v1` as well, which produced
//! `/api/v1/api/v1/...` and 404'd the real paths. This test pins the merge so
//! the doubling cannot come back.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use makhzanko_api::{pg, v1, AppConfig};

fn test_config() -> Arc<AppConfig> {
    Arc::new(AppConfig {
        database_url: "mongodb://localhost:27017".to_string(),
        postgres_url: None,
        database_max_conns: 1,
        jwt_secret: "0123456789abcdef0123456789abcdef".to_string(),
        port: 0,
        frontend_url: "http://localhost:3000".to_string(),
        environment: "test".to_string(),
    })
}

#[tokio::test]
async fn v1_paths_are_not_doubled() {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("skipping: DATABASE_URL is not set");
            return;
        }
    };

    let pool = pg::connect(&database_url, 5).await.expect("connect to postgres");
    pg::migrate(&pool).await.expect("migrate");

    // Mounted the way the Vercel function mounts it.
    let app: axum::Router = axum::Router::new().merge(v1::routes(pool, test_config()));

    // The real path is routed: a wrong password reaches the handler and comes
    // back 401, which proves the route exists (a missing route would be 404).
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"email":"nobody@example.com","password":"wrong-password"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // The doubled path is not routed.
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/api/v1/auth/login")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"email":"nobody@example.com","password":"wrong-password"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
