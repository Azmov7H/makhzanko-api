//! The stock movement ledger against a real database.
//!
//! Three things must hold: a movement moves the balance by exactly its delta,
//! a movement that would go below zero is refused, and the ledger is private to
//! its tenant.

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

fn number(value: &Value) -> f64 {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("not a decimal string: {value}"));
    text.parse()
        .unwrap_or_else(|_| panic!("not a number: {value}"))
}

#[tokio::test]
async fn movements_move_the_balance_and_are_kept_as_a_ledger() {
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

    let (status, warehouse) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Main store", "code": "MAIN" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{warehouse}");
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (status, product) = post(
        &app,
        "/api/v1/products",
        &token,
        json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "12.50" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{product}");
    let product_id = product["id"].as_str().expect("product id").to_string();

    // 1. Stock in: the level starts at zero and moves up by the delta.
    let (status, created) = post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "5",
            "reason": "delivery",
            "note": "first shipment",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(number(&created["quantity"]), 5.0, "{created}");
    assert_eq!(number(&created["movement"]["delta"]), 5.0, "{created}");
    assert_eq!(created["movement"]["reason"], "delivery");

    // 2. Stock out: the same level moves down.
    let (status, created) = post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "-2",
            "reason": "sale",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(number(&created["quantity"]), 3.0, "{created}");

    // 3. The balance agrees, and the ledger holds both movements newest first.
    let (status, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(number(&stock[0]["quantity"]), 3.0, "{stock}");

    let (status, ledger) = get(&app, "/api/v1/stock/movements", &token).await;
    assert_eq!(status, StatusCode::OK);
    let rows = ledger.as_array().expect("ledger array");
    assert_eq!(rows.len(), 2, "{ledger}");
    assert_eq!(number(&rows[0]["delta"]), -2.0, "{ledger}");
    assert_eq!(rows[0]["reason"], "sale");
    assert_eq!(number(&rows[1]["delta"]), 5.0, "{ledger}");

    // 4. An out larger than the shelf is refused, and changes nothing.
    let (status, error) = post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "-100",
            "reason": "sale",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    let (_, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(number(&stock[0]["quantity"]), 3.0, "a refused out must not move stock: {stock}");
    let (_, ledger) = get(&app, "/api/v1/stock/movements", &token).await;
    assert_eq!(ledger.as_array().expect("array").len(), 2, "{ledger}");

    // 5. A movement with no delta is not a movement.
    let (status, _) = post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "0",
            "reason": "count",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 6. Another tenant cannot move this stock and sees no ledger.
    let other = register_tenant(&app, "b").await;
    let (status, _) = post(
        &app,
        "/api/v1/stock/movements",
        &other,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "1",
            "reason": "delivery",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, ledger) = get(&app, "/api/v1/stock/movements", &other).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ledger.as_array().expect("array").len(), 0, "{ledger}");
}
