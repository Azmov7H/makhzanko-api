//! Sales against a real database.
//!
//! A sale must do four things at once: number itself inside its tenant, keep
//! the price it was sold at, take the stock down, and leave a movement behind.
//! A sale that cannot be filled is refused and changes nothing.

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
    text.parse().unwrap_or_else(|_| panic!("not a number: {value}"))
}

#[tokio::test]
async fn a_sale_numbers_itself_keeps_its_price_and_moves_the_stock() {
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

    let (_, warehouse) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Main store", "code": "MAIN" }),
    )
    .await;
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (_, product) = post(
        &app,
        "/api/v1/products",
        &token,
        json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "12.50" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("product id").to_string();

    // Ten kilograms on the shelf.
    let (status, _) = post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "10",
            "reason": "delivery",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 1. Sell three: the total comes from the product's price, the number is 1.
    let (status, sale) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "3" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sale}");
    assert_eq!(sale["number"], 1);
    assert_eq!(number(&sale["total"]), 37.5, "{sale}");
    assert_eq!(number(&sale["items"][0]["unitPrice"]), 12.5, "{sale}");
    assert_eq!(number(&sale["items"][0]["lineTotal"]), 37.5, "{sale}");
    let sale_id = sale["id"].as_str().expect("sale id").to_string();

    // 2. The shelf is down to seven and the ledger explains why.
    let (_, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(number(&stock[0]["quantity"]), 7.0, "{stock}");

    let (_, ledger) = get(&app, "/api/v1/stock/movements", &token).await;
    let rows = ledger.as_array().expect("ledger");
    assert_eq!(rows.len(), 2, "{ledger}");
    assert_eq!(number(&rows[0]["delta"]), -3.0, "{ledger}");
    assert_eq!(rows[0]["reason"], "sale");

    // 3. The sale reads back with its line, and the list shows it.
    let (status, fetched) = get(&app, &format!("/api/v1/sales/{sale_id}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["items"].as_array().expect("items").len(), 1);

    let (status, list) = get(&app, "/api/v1/sales", &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("sales").len(), 1, "{list}");

    // 4. A second sale numbers itself 2, and a price given by hand is used.
    let (status, second) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "2", "unitPrice": "10" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["number"], 2);
    assert_eq!(number(&second["total"]), 20.0, "{second}");

    // 5. Selling more than the shelf holds is refused and changes nothing.
    let (status, error) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "100" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    let (_, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(number(&stock[0]["quantity"]), 5.0, "{stock}");

    // 6. A sale with no items is not a sale.
    let (status, _) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({ "warehouseId": warehouse_id, "items": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 7. Another tenant can neither read the sale nor sell out of this warehouse.
    let other = register_tenant(&app, "b").await;
    let (status, _) = get(&app, &format!("/api/v1/sales/{sale_id}"), &other).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = post(
        &app,
        "/api/v1/sales",
        &other,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A wrong sale has to be cancellable: the row stays, the stock comes back, and
/// the journal keeps both the sale and its reversal, so the books still balance.
#[tokio::test]
async fn a_sale_can_be_cancelled_and_its_reversal_is_posted() {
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
    let token = register_tenant(&app, "void").await;

    let (_, warehouse) = post(
        &app,
        "/api/v1/warehouses",
        &token,
        json!({ "name": "Main store", "code": "MAIN" }),
    )
    .await;
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (_, product) = post(
        &app,
        "/api/v1/products",
        &token,
        json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "12.50" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("product id").to_string();

    post(
        &app,
        "/api/v1/stock/movements",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "10",
            "reason": "delivery",
        }),
    )
    .await;

    let (status, sale) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "3" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sale}");
    let sale_id = sale["id"].as_str().expect("sale id").to_string();

    // Cancel it, with the reason the shopkeeper typed.
    let (status, cancelled) = post(
        &app,
        &format!("/api/v1/sales/{sale_id}/void"),
        &token,
        json!({ "reason": "wrong customer" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert!(cancelled["voidedAt"].is_string(), "{cancelled}");
    assert_eq!(cancelled["voidedReason"], "wrong customer");

    // The goods are back on the shelf.
    let (_, stock) = get(&app, "/api/v1/stock", &token).await;
    assert_eq!(number(&stock[0]["quantity"]), 10.0, "{stock}");

    // The journal keeps the sale and posts its reversal beside it.
    let (_, journal) = get(&app, "/api/v1/journal", &token).await;
    let entries = journal.as_array().expect("journal");
    assert_eq!(entries.len(), 2, "{journal}");
    let original = entries
        .iter()
        .find(|entry| entry["source"] == "sale")
        .unwrap_or_else(|| panic!("the sale entry is gone: {journal}"));
    let reversal = entries
        .iter()
        .find(|entry| entry["source"] == "sale_void")
        .unwrap_or_else(|| panic!("no reversal entry: {journal}"));
    // The sale credited sales and debited the drawer; the reversal does the
    // opposite, line for line.
    let side = |entry: &Value, code: &str, field: &str| -> f64 {
        entry["lines"]
            .as_array()
            .map(|lines| {
                lines
                    .iter()
                    .filter(|line| line["code"] == code)
                    .map(|line| number(&line[field]))
                    .sum()
            })
            .unwrap_or_default()
    };
    assert_eq!(side(original, "4000", "credit"), 37.5, "{original}");
    assert_eq!(side(original, "1100", "debit"), 37.5, "{original}");
    assert_eq!(side(reversal, "4000", "debit"), 37.5, "{reversal}");
    assert_eq!(side(reversal, "1100", "credit"), 37.5, "{reversal}");

    // The books are back where they started, and they still agree.
    let (_, sheet) = get(&app, "/api/v1/balance-sheet", &token).await;
    assert_eq!(number(&sheet["revenue"]), 0.0, "{sheet}");
    assert_eq!(number(&sheet["assets"]), 0.0, "{sheet}");
    assert_eq!(sheet["balanced"], true, "{sheet}");

    // A second cancellation is refused rather than posting a second reversal.
    let (status, again) = post(
        &app,
        &format!("/api/v1/sales/{sale_id}/void"),
        &token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
}
