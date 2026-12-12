//! Returns against a real database.
//!
//! A return is the one place where stock comes back and money goes out in the
//! same breath, so these tests check the whole chain: the line can only come
//! back once, the shelf count goes up by exactly what came back, the sale says
//! part of it was returned, and a credit cancels what is still owed before any
//! cash leaves the till.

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
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        panic!(
            "not json: {}",
            String::from_utf8_lossy(&bytes)
        )
    })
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

/// Decimals come back as strings so nothing is rounded on the way out.
fn number(value: &Value) -> f64 {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("not a decimal string: {value}"));
    text.parse().unwrap_or_else(|_| panic!("not a number: {value}"))
}

/// A shop with one warehouse holding `stock` of a 10.00 product, and one
/// customer, ready to sell to.
async fn shop(app: &axum::Router, token: &str, label: &str, stock: &str) -> (String, String, String) {
    let (_, warehouse) = post(
        app,
        "/api/v1/warehouses",
        token,
        json!({ "name": format!("Store {label}"), "code": "MAIN" }),
    )
    .await;
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (_, product) = post(
        app,
        "/api/v1/products",
        token,
        json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "10.00" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("product id").to_string();

    let (status, _) = post(
        app,
        "/api/v1/stock/movements",
        token,
        json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": stock,
            "reason": "delivery",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "stock in");

    let (_, customer) = post(
        app,
        "/api/v1/customers",
        token,
        json!({ "name": format!("Customer {label}") }),
    )
    .await;
    let customer_id = customer["id"].as_str().expect("customer id").to_string();

    (warehouse_id, product_id, customer_id)
}

async fn shelf(app: &axum::Router, token: &str, product_id: &str) -> f64 {
    let (status, stock) = get(app, "/api/v1/stock", token).await;
    assert_eq!(status, StatusCode::OK, "{stock}");
    let rows = stock.as_array().expect("stock array");
    let row = rows
        .iter()
        .find(|row| row["productId"] == product_id)
        .unwrap_or_else(|| panic!("no stock row for {product_id}: {stock}"));
    number(&row["quantity"])
}

#[tokio::test]
async fn a_return_puts_the_stock_back_and_cancels_what_is_owed() {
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
    let token = register_tenant(&app, "ret").await;
    let (warehouse_id, product_id, customer_id) = shop(&app, &token, "ret", "10").await;

    // Three kilos on credit: the customer owes 30.00 and the shelf has 7.
    let (status, sale) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "customerId": customer_id,
            "paid": false,
            "items": [{ "productId": product_id, "quantity": "3" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sale}");
    let sale_id = sale["id"].as_str().expect("sale id").to_string();
    assert_eq!(shelf(&app, &token, &product_id).await, 7.0);

    // 1. The shopkeeper finds the sale by who bought it, without an invoice number.
    let (status, found) = get(&app, &format!("/api/v1/sales?customerId={customer_id}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let rows = found.as_array().expect("sales array");
    assert_eq!(rows.len(), 1, "{found}");
    assert_eq!(rows[0]["id"], sale_id, "{found}");
    assert_eq!(number(&rows[0]["returnedTotal"]), 0.0, "{found}");

    // 2. Nothing has come back yet.
    let (status, detail) = get(&app, &format!("/api/v1/sales/{sale_id}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let line = detail["items"]
        .as_array()
        .expect("items")
        .first()
        .expect("one line")
        .clone();
    let sale_item_id = line["id"].as_str().expect("sale item id").to_string();
    assert_eq!(number(&line["returnedQuantity"]), 0.0, "{detail}");
    assert_eq!(detail["returns"].as_array().expect("returns").len(), 0);

    // 3. One kilo comes back, settled against what is still owed.
    let (status, ret) = post(
        &app,
        "/api/v1/returns",
        &token,
        json!({
            "saleId": sale_id,
            "method": "credit",
            "reason": "المقاس غلط",
            "items": [{ "saleItemId": sale_item_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ret}");
    assert_eq!(number(&ret["total"]), 10.0, "{ret}");
    assert_eq!(number(&ret["credited"]), 10.0, "the debt is what absorbs it: {ret}");
    assert_eq!(number(&ret["cash"]), 0.0, "nothing leaves the till: {ret}");
    assert_eq!(ret["method"], "credit", "{ret}");
    assert_eq!(ret["reason"], "المقاس غلط", "{ret}");

    // 4. The goods are back on the shelf.
    assert_eq!(shelf(&app, &token, &product_id).await, 8.0);

    // 5. The sale now says part of it came back, in both directions.
    let (status, detail) = get(&app, &format!("/api/v1/sales/{sale_id}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(number(&detail["items"][0]["returnedQuantity"]), 1.0, "{detail}");
    assert_eq!(detail["returns"].as_array().expect("returns").len(), 1, "{detail}");

    let (_, found) = get(&app, &format!("/api/v1/sales?customerId={customer_id}"), &token).await;
    assert_eq!(number(&found[0]["returnedTotal"]), 10.0, "{found}");

    // 6. Only two kilos are left to come back, and a third is refused.
    let (status, _) = post(
        &app,
        "/api/v1/returns",
        &token,
        json!({
            "saleId": sale_id,
            "method": "credit",
            "items": [{ "saleItemId": sale_item_id, "quantity": "3" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "more than was sold cannot come back");

    // 7. The second return can still be found by the sale it belongs to.
    let (status, list) = get(&app, &format!("/api/v1/returns?saleId={sale_id}"), &token).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().expect("returns").len(), 1, "{list}");
    let return_id = list[0]["id"].as_str().expect("return id").to_string();

    // 8. Another shop sees nothing of it.
    let other = register_tenant(&app, "ret-other").await;
    let (status, _) = get(&app, &format!("/api/v1/returns/{return_id}"), &other).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = post(
        &app,
        "/api/v1/returns",
        &other,
        json!({
            "saleId": sale_id,
            "method": "cash",
            "items": [{ "saleItemId": sale_item_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another shop's sale cannot be returned against");
}

#[tokio::test]
async fn a_paid_sale_returns_cash_and_a_cancelled_sale_takes_none() {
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
    let token = register_tenant(&app, "paid").await;
    let (warehouse_id, product_id, customer_id) = shop(&app, &token, "paid", "10").await;

    // Two kilos, paid on the spot: there is no debt for a credit to cancel, so
    // a credit return has to pay the customer in cash instead.
    let (status, sale) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "customerId": customer_id,
            "paid": true,
            "items": [{ "productId": product_id, "quantity": "2" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sale}");
    let sale_id = sale["id"].as_str().expect("sale id").to_string();
    let (_, detail) = get(&app, &format!("/api/v1/sales/{sale_id}"), &token).await;
    let sale_item_id = detail["items"][0]["id"].as_str().expect("line").to_string();

    let (status, ret) = post(
        &app,
        "/api/v1/returns",
        &token,
        json!({
            "saleId": sale_id,
            "method": "credit",
            "items": [{ "saleItemId": sale_item_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ret}");
    assert_eq!(number(&ret["credited"]), 0.0, "a paid sale leaves no debt to cancel: {ret}");
    assert_eq!(number(&ret["cash"]), 10.0, "so the money goes back in cash: {ret}");

    // A cancelled sale has nothing to return against.
    let (status, cancelled) = post(
        &app,
        "/api/v1/sales",
        &token,
        json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    let cancelled_id = cancelled["id"].as_str().expect("sale id").to_string();
    post(
        &app,
        &format!("/api/v1/sales/{cancelled_id}/void"),
        &token,
        json!({ "reason": "wrong customer" }),
    )
    .await;
    let (_, cancelled_detail) = get(&app, &format!("/api/v1/sales/{cancelled_id}"), &token).await;
    let cancelled_item = cancelled_detail["items"][0]["id"].as_str().expect("line").to_string();

    let (status, _) = post(
        &app,
        "/api/v1/returns",
        &token,
        json!({
            "saleId": cancelled_id,
            "method": "cash",
            "items": [{ "saleItemId": cancelled_item, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The method has to be one the shop actually offers.
    let (status, _) = post(
        &app,
        "/api/v1/returns",
        &token,
        json!({
            "saleId": sale_id,
            "method": "store-credit",
            "items": [{ "saleItemId": sale_item_id, "quantity": "1" }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
