//! Inventory counts against a real database.
//!
//! The case worth guarding is the one a shop hits on its first real count: stock
//! moves while the count is open. The difference the shopkeeper signs off is
//! counted against the books at opening; the adjustment that is written has to be
//! counted against the shelf at closing, or the sale made during the count is
//! subtracted twice.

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
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("not json: {}", String::from_utf8_lossy(&bytes)))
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
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(match body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

fn number(value: &Value) -> f64 {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("not a decimal string: {value}"));
    text.parse().unwrap_or_else(|_| panic!("not a number: {value}"))
}

async fn shelf(app: &axum::Router, token: &str, product_id: &str) -> f64 {
    let (status, stock) = send(app, "GET", "/api/v1/stock", token, None).await;
    assert_eq!(status, StatusCode::OK, "{stock}");
    let row = stock
        .as_array()
        .expect("stock array")
        .iter()
        .find(|row| row["productId"] == product_id)
        .unwrap_or_else(|| panic!("no stock row: {stock}"))
        .clone();
    number(&row["quantity"])
}

#[tokio::test]
async fn a_count_is_a_draft_until_it_is_closed_and_a_sale_during_it_is_not_counted_twice() {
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
    let token = register_tenant(&app, "audit").await;

    let (_, warehouse) = send(
        &app,
        "POST",
        "/api/v1/warehouses",
        &token,
        Some(json!({ "name": "Main store", "code": "MAIN" })),
    )
    .await;
    let warehouse_id = warehouse["id"].as_str().expect("warehouse id").to_string();

    let (_, product) = send(
        &app,
        "POST",
        "/api/v1/products",
        &token,
        Some(json!({ "sku": "TEA-1", "name": "Black tea", "unit": "kg", "price": "10.00" })),
    )
    .await;
    let product_id = product["id"].as_str().expect("product id").to_string();

    send(
        &app,
        "POST",
        "/api/v1/stock/movements",
        &token,
        Some(json!({
            "warehouseId": warehouse_id,
            "productId": product_id,
            "delta": "10",
            "reason": "delivery",
        })),
    )
    .await;
    assert_eq!(shelf(&app, &token, &product_id).await, 10.0);

    // 1. Open a count: the books say 10.
    let (status, count) = send(
        &app,
        "POST",
        "/api/v1/audits",
        &token,
        Some(json!({ "warehouseId": warehouse_id, "note": "جرد آخر اليوم" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{count}");
    let count_id = count["id"].as_str().expect("count id").to_string();
    assert_eq!(count["closedAt"], Value::Null, "{count}");
    let line = count["items"].as_array().expect("lines")[0].clone();
    let line_id = line["id"].as_str().expect("line id").to_string();
    assert_eq!(number(&line["expected"]), 10.0, "{line}");
    assert_eq!(line["counted"], Value::Null, "{line}");

    // 2. A second count on the same warehouse is refused while this one is open.
    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/audits",
        &token,
        Some(json!({ "warehouseId": warehouse_id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 3. A sale of three goes through while the count is open.
    let (status, sale) = send(
        &app,
        "POST",
        "/api/v1/sales",
        &token,
        Some(json!({
            "warehouseId": warehouse_id,
            "items": [{ "productId": product_id, "quantity": "3" }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sale}");
    assert_eq!(shelf(&app, &token, &product_id).await, 7.0);

    // 4. He counts seven. Saving is a draft: the shelf does not move.
    let (status, saved) = send(
        &app,
        "PATCH",
        &format!("/api/v1/audits/{count_id}/lines"),
        &token,
        Some(json!({ "lines": [{ "lineId": line_id, "counted": "7" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(number(&saved["items"][0]["difference"]), -3.0, "{saved}");
    assert_eq!(shelf(&app, &token, &product_id).await, 7.0, "a draft moves nothing");

    // 5. Closing it writes nothing for the three that already left in a sale.
    let (status, closed) = send(
        &app,
        "POST",
        &format!("/api/v1/audits/{count_id}/close"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert!(closed["closedAt"].is_string(), "{closed}");
    assert_eq!(
        shelf(&app, &token, &product_id).await,
        7.0,
        "the sale is not subtracted a second time"
    );
    assert_eq!(number(&closed["items"][0]["liveAtClose"]), 7.0, "{closed}");
    assert_eq!(number(&closed["items"][0]["adjustment"]), 0.0, "{closed}");
    assert_eq!(number(&closed["items"][0]["difference"]), -3.0, "{closed}");

    // 6. A closed count cannot be edited or closed again.
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/audits/{count_id}/lines"),
        &token,
        Some(json!({ "lines": [{ "lineId": line_id, "counted": "1" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/audits/{count_id}/close"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 7. A count that finds a real shortage does move the shelf, by the difference
    //    against what was on it at closing.
    let (status, second) = send(
        &app,
        "POST",
        "/api/v1/audits",
        &token,
        Some(json!({ "warehouseId": warehouse_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let second_id = second["id"].as_str().expect("count id").to_string();
    let second_line = second["items"].as_array().expect("lines")[0].clone();
    let second_line_id = second_line["id"].as_str().expect("line id").to_string();
    assert_eq!(number(&second_line["expected"]), 7.0, "{second_line}");

    send(
        &app,
        "PATCH",
        &format!("/api/v1/audits/{second_id}/lines"),
        &token,
        Some(json!({ "lines": [{ "lineId": second_line_id, "counted": "5" }] })),
    )
    .await;
    let (status, closed) = send(
        &app,
        "POST",
        &format!("/api/v1/audits/{second_id}/close"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    assert_eq!(shelf(&app, &token, &product_id).await, 5.0);
    assert_eq!(number(&closed["items"][0]["adjustment"]), -2.0, "{closed}");

    // 8. Another shop sees none of it.
    let other = register_tenant(&app, "audit-other").await;
    let (status, _) = send(&app, "GET", &format!("/api/v1/audits/{count_id}"), &other, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, list) = send(&app, "GET", "/api/v1/audits", &other, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("array").len(), 0, "{list}");
}
