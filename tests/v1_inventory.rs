//! Warehouses, products and stock levels against a real database.
//!
//! The point of this test is the tenant boundary and the upsert: stock written
//! by one shop must be invisible to another, and adjusting the same pair twice
//! must move one row rather than create a second.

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

/// Quantities come back as decimal strings whose scale follows the column, so
/// compare the value, not the padding.
fn quantity(level: &Value) -> f64 {
    let text = level["quantity"]
        .as_str()
        .unwrap_or_else(|| panic!("quantity is not a string: {level}"));
    text.parse()
        .unwrap_or_else(|_| panic!("quantity is not a number: {level}"))
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Registers a fresh tenant and returns its bearer token.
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

async fn post(app: &axum::Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

async fn get(app: &axum::Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn stock_moves_one_row_and_stays_inside_its_tenant() {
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

    // 1. A warehouse and a product, both new.
    let (status, warehouse) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Main store", "code": "MAIN" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "warehouse: {warehouse}");
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (status, product) = post(
        &app,
        "/api/v1/products",
        &token,
        json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "12.50" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "product: {product}");
    let product_id = product["id"].as_str().expect("product id").to_string();
    assert_eq!(product["unit"], "kg");

    // 2. Stock is written once, then moved in place.
    let (status, level) = post(
        &app,
        "/api/v1/stock/adjust",
        &token,
        json!({ "warehouseId": warehouse_id, "productId": product_id, "quantity": "5.500" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "first adjust: {level}");
    assert_eq!(quantity(&level), 5.5, "first adjust: {level}");

    let (status, level) = post(
        &app,
        "/api/v1/stock/adjust",
        &token,
        json!({ "warehouseId": warehouse_id, "productId": product_id, "quantity": "3" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "second adjust: {level}");
    assert_eq!(quantity(&level), 3.0, "second adjust: {level}");

    let (status, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(status, StatusCode::OK);
    let rows = stock.as_array().expect("stock array");
    assert_eq!(rows.len(), 1, "the second adjust must not add a row: {stock}");
    assert_eq!(quantity(&rows[0]), 3.0, "{stock}");

    // 3. The same code or SKU twice is a conflict, not a duplicate row.
    let (status, _) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Second store", "code": "MAIN" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = post(
        &app,
        "/api/v1/products",
        &token,
        json!({ "sku": "TEA-1", "name": "Another tea" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 4. Another tenant cannot touch this stock, and cannot even see it.
    let other = register_tenant(&app, "b").await;

    let (status, _) = post(
        &app,
        "/api/v1/stock/adjust",
        &other,
        json!({ "warehouseId": warehouse_id, "productId": product_id, "quantity": "99" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, stock) = get(&app, "/api/v1/stock", &other).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stock.as_array().expect("array").len(), 0, "{stock}");

    // 5. No token, no stock.
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/stock")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

async fn patch(app: &axum::Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(uri)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

#[tokio::test]
async fn a_warehouse_is_read_and_renamed_in_place() {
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
    let token = register_tenant(&app, "w").await;

    let (status, warehouse) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Main store", "code": "MAIN" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{warehouse}");
    let id = warehouse["id"].as_str().expect("warehouse id").to_string();
    let uri = format!("/api/v1/warehouses/{id}");

    // 1. One warehouse is readable on its own.
    let (status, read) = get(&app, &uri, &token).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["name"], "Main store", "{read}");
    assert_eq!(read["code"], "MAIN", "{read}");

    // 2. Renaming keeps the code, and trimming happens on the way in.
    let (status, renamed) = patch(&app, &uri, &token, json!({ "name": "  Main warehouse  " })).await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "Main warehouse", "{renamed}");
    assert_eq!(renamed["code"], "MAIN", "{renamed}");

    // 3. An empty name is refused rather than stored.
    let (status, _) = patch(&app, &uri, &token, json!({ "name": "   " })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 4. A code another warehouse already uses is a conflict.
    let (status, _) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Second store", "code": "SECOND" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = patch(&app, &uri, &token, json!({ "code": "SECOND" })).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 5. Another tenant cannot read it and cannot rename it.
    let other = register_tenant(&app, "x").await;
    let (status, _) = get(&app, &uri, &other).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = patch(&app, &uri, &other, json!({ "name": "Taken" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
