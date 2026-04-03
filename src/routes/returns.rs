use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/returns", get(list_returns).post(create_return))
        .route("/api/returns/{id}", get(get_return))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReturnModel {
    #[serde(rename = "_id")]
    pub id: String,
    pub token: String,
    #[serde(rename = "invoiceId")]
    pub invoice_id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "returnType")]
    pub return_type: String,
    pub reason: String,
    pub notes: Option<String>,
    #[serde(rename = "itemsTotal")]
    pub items_total: String,
    #[serde(rename = "discountShare")]
    pub discount_share: String,
    #[serde(rename = "refundAmount")]
    pub refund_amount: String,
    pub status: String,
    #[serde(rename = "paymentType")]
    pub payment_type: crate::models::PaymentType,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateReturnItemRequest {
    #[serde(rename = "productId")]
    pub product_id: String,
    pub quantity: i32,
    pub price: f64,
}

#[derive(Deserialize)]
pub struct CreateReturnRequest {
    #[serde(rename = "invoiceId")]
    pub invoice_id: String,
    #[serde(rename = "returnType")]
    pub return_type: String,
    pub reason: String,
    pub notes: Option<String>,
    pub items: Vec<CreateReturnItemRequest>,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: String,
}

async fn list_returns(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<ReturnModel>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let returns_col = state.db.db.collection::<ReturnModel>("Return");
    let mut cursor = returns_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "createdAt": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut returns = Vec::new();
    while let Ok(Some(r)) = cursor.try_next().await {
        returns.push(r);
    }

    Ok(Json(returns))
}

async fn get_return(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<ReturnModel>> {
    let returns_col = state.db.db.collection::<ReturnModel>("Return");
    let ret = returns_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Return not found".to_string()))?;

    Ok(Json(ret))
}

async fn create_return(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateReturnRequest>,
) -> ApiResult<Json<ReturnModel>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest("No items in return".to_string()));
    }

    let invoices_col = state.db.db.collection::<mongodb::bson::Document>("Invoice");
    let invoice_exists = invoices_col
        .find_one(doc! { "_id": &body.invoice_id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?;

    if invoice_exists.is_none() {
        return Err(ApiError::NotFound("Invoice not found".to_string()));
    }

    let mut items_total = 0.0;
    for item in &body.items {
        items_total += item.price * (item.quantity as f64);
    }

    let refund_amount = items_total;
    let return_id = crate::routes::auth_routes::generate_cuid_public();

    let year = chrono::Utc::now().format("%Y").to_string();
    let token = format!("RET-{}-{}", year, crate::routes::auth_routes::generate_cuid_public().chars().skip(1).take(5).collect::<String>());

    let return_obj = ReturnModel {
        id: return_id.clone(),
        token,
        invoice_id: body.invoice_id.clone(),
        tenant_id: ctx.tenant_id.clone(),
        return_type: body.return_type.clone(),
        reason: body.reason.clone(),
        notes: body.notes.clone(),
        items_total: Decimal::from_f64_retain(items_total).unwrap_or_default().to_string(),
        discount_share: "0".to_string(),
        refund_amount: Decimal::from_f64_retain(refund_amount).unwrap_or_default().to_string(),
        status: "COMPLETED".to_string(),
        payment_type: crate::models::PaymentType::Cash,
        created_at: chrono::Utc::now().naive_utc().to_string(),
    };

    let returns_col = state.db.db.collection::<ReturnModel>("Return");
    returns_col.insert_one(&return_obj).await.map_err(ApiError::Database)?;

    let return_items_col = state.db.db.collection::<mongodb::bson::Document>("ReturnItem");
    let stock_col = state.db.db.collection::<mongodb::bson::Document>("Stock");

    for item in &body.items {
        let item_id = crate::routes::auth_routes::generate_cuid_public();

        return_items_col.insert_one(doc! {
            "_id": item_id,
            "returnId": &return_id,
            "productId": &item.product_id,
            "quantity": item.quantity,
            "price": Decimal::from_f64_retain(item.price).unwrap_or_default().to_string(),
            "cost": "0"
        })
        .await
        .map_err(ApiError::Database)?;

        let stock_id = crate::routes::auth_routes::generate_cuid_public();
        stock_col.update_one(
            doc! { "warehouseId": &body.warehouse_id, "productId": &item.product_id, "tenantId": &ctx.tenant_id },
            doc! { "$inc": { "quantity": item.quantity }, "$setOnInsert": { "_id": stock_id } }
        )
        .upsert(true)
        .await
        .map_err(ApiError::Database)?;
    }

    Ok(Json(return_obj))
}
