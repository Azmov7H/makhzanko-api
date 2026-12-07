//! Customers against a real database.
//!
//! A customer is created once, found again, edited in place, and never visible
//! to another tenant. A repeated phone number is a conflict, not a twin.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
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

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn register_tenant(app: &axum::Router, label: &str) -> String {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "business_name": format!("Shop {label}"),
                        "slug": format!("shop-{label}-{suffix}"),
                        "email": format!("owner-{label}-{suffix}@example.com"),
                        "password": "a-long-enough-password",
                        "name": "Owner",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await["token"]
        .as_str()
        .expect("token")
        .to_string()
}

async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn a_customer_is_created_edited_and_kept_inside_its_tenant() {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("skipping: DATABASE_URL is not set");
            return;
        }
    };

    let pool = pg::connect(&database_url, 5).await.expect("connect to postgres");
    pg::migrate(&pool).await.expect("migrate");

    let app: axum::Router = v1::routes(pool, test_config());
    let token = register_tenant(&app, "a").await;

    // 1. Create: a blank address is stored as nothing, not as an empty string.
    let (status, customer) = send(
        &app,
        "POST",
        "/api/v1/customers",
        &token,
        Some(json!({
            "name": "  Umm Ahmed  ",
            "phone": "0100 000 0000",
            "email": "",
            "address": "Nasr City, Cairo",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{customer}");
    assert_eq!(customer["name"], "Umm Ahmed");
    assert_eq!(customer["phone"], "0100 000 0000");
    assert_eq!(customer["email"], Value::Null);
    let id = customer["id"].as_str().expect("id").to_string();

    // 2. The same phone number twice is a conflict.
    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/customers",
        &token,
        Some(json!({ "name": "Someone else", "phone": "0100 000 0000" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 3. A customer with no phone number is fine, and is not a conflict.
    let (status, anonymous) = send(
        &app,
        "POST",
        "/api/v1/customers",
        &token,
        Some(json!({ "name": "Walk-in" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{anonymous}");
    assert_eq!(anonymous["phone"], Value::Null);

    // 4. Read it back, and find it by name.
    let (status, fetched) = send(&app, "GET", &format!("/api/v1/customers/{id}"), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["address"], "Nasr City, Cairo");

    let (status, found) = send(&app, "GET", "/api/v1/customers?q=Ahmed", &token, None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = found.as_array().expect("array");
    assert_eq!(rows.len(), 1, "{found}");
    assert_eq!(rows[0]["id"].as_str(), Some(id.as_str()));

    // 5. Edit: the name changes, an empty phone clears it, an omitted field stays.
    let (status, updated) = send(
        &app,
        "PATCH",
        &format!("/api/v1/customers/{id}"),
        &token,
        Some(json!({ "name": "Umm Ahmed Ali", "phone": "" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "Umm Ahmed Ali");
    assert_eq!(updated["phone"], Value::Null);
    assert_eq!(updated["address"], "Nasr City, Cairo", "an omitted field must not be cleared");

    // 6. Another tenant cannot see or edit this customer.
    let other = register_tenant(&app, "b").await;
    let (status, _) = send(&app, "GET", &format!("/api/v1/customers/{id}"), &other, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/customers/{id}"),
        &other,
        Some(json!({ "name": "Hijacked" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, theirs) = send(&app, "GET", "/api/v1/customers", &other, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(theirs.as_array().expect("array").len(), 0, "{theirs}");
}
