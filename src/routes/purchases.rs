use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use rust_decimal::Decimal;
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::PurchaseOrder;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/purchases", get(list_purchases).post(create_purchase))
        .route("/api/purchases/{id}", get(get_purchase))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreatePurchaseItemRequest {
    #[serde(rename = "productId")]
    pub product_id: String,
    pub quantity: i32,
    pub cost: f64,
}

#[derive(Deserialize)]
pub struct CreatePurchaseRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: String,
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<String>,
    #[serde(rename = "supplierName")]
    pub supplier_name: Option<String>,
    pub items: Vec<CreatePurchaseItemRequest>,
}

async fn list_purchases(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<PurchaseOrder>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let purchases_col = state.db.db.collection::<PurchaseOrder>("PurchaseOrder");
    let mut cursor = purchases_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "date": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut purchases = Vec::new();
    while let Ok(Some(po)) = cursor.try_next().await {
        purchases.push(po);
    }

    Ok(Json(purchases))
}

async fn get_purchase(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<PurchaseOrder>> {
    let purchases_col = state.db.db.collection::<PurchaseOrder>("PurchaseOrder");
    let order = purchases_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Purchase Order not found".to_string()))?;

    Ok(Json(order))
}

async fn create_purchase(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreatePurchaseRequest>,
) -> ApiResult<Json<PurchaseOrder>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest("No items in purchase order".to_string()));
    }

    let purchases_col = state.db.db.collection::<PurchaseOrder>("PurchaseOrder");

    let last_po = purchases_col
        .find_one(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "number": -1 })
        .await
        .map_err(ApiError::Database)?;
        
    let next_number = last_po.map(|p| p.number).unwrap_or(0) + 1;

    let mut total = 0.0;
    for item in &body.items {
        total += item.cost * (item.quantity as f64);
    }

    let po_id = crate::routes::auth_routes::generate_cuid_public();

    let purchase_order = PurchaseOrder {
        id: po_id.clone(),
        number: next_number,
        supplier_name: body.supplier_name.clone(),
        supplier_id: body.supplier_id.clone(),
        total: Decimal::from_f64_retain(total).unwrap_or_default(),
        date: chrono::Utc::now().naive_utc(),
        status: "RECEIVED".to_string(),
        tenant_id: ctx.tenant_id.clone(),
        warehouse_id: body.warehouse_id.clone(),
    };

    purchases_col.insert_one(&purchase_order).await.map_err(ApiError::Database)?;

    let products_col = state.db.db.collection::<mongodb::bson::Document>("Product");
    let purchase_items_col = state.db.db.collection::<mongodb::bson::Document>("PurchaseItem");
    let stock_col = state.db.db.collection::<mongodb::bson::Document>("Stock");

    for item in &body.items {
        let item_id = crate::routes::auth_routes::generate_cuid_public();

        purchase_items_col.insert_one(doc! {
            "_id": item_id,
            "quantity": item.quantity,
            "cost": Decimal::from_f64_retain(item.cost).unwrap_or_default().to_string(),
            "productId": &item.product_id,
            "purchaseId": &po_id
        }).await.map_err(ApiError::Database)?;

        // Update Stock (increase)
        let stock_id = crate::routes::auth_routes::generate_cuid_public();
        stock_col.update_one(
            doc! { "warehouseId": &body.warehouse_id, "productId": &item.product_id, "tenantId": &ctx.tenant_id },
            doc! { "$inc": { "quantity": item.quantity }, "$setOnInsert": { "_id": stock_id } }
        )
        .upsert(true)
        .await
        .map_err(ApiError::Database)?;

        // Update Product Cost
        products_col.update_one(
            doc! { "_id": &item.product_id, "tenantId": &ctx.tenant_id },
            doc! { "$set": { "cost": Decimal::from_f64_retain(item.cost).unwrap_or_default().to_string() } }
        ).await.map_err(ApiError::Database)?;
    }

    Ok(Json(purchase_order))
}
