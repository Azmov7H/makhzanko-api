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

    let mut session = state
        .db
        .client
        .start_session()
        .await
        .map_err(ApiError::Database)?;
    session.start_transaction().await.map_err(ApiError::Database)?;

    match persist_return(&state, &ctx, &body, &mut session).await {
        Ok(record) => {
            session.commit_transaction().await.map_err(ApiError::Database)?;
            Ok(Json(record))
        }
        Err(err) => {
            let _ = session.abort_transaction().await;
            Err(err)
        }
    }
}

async fn persist_return(
    state: &AppState,
    ctx: &TenantContext,
    body: &CreateReturnRequest,
    session: &mut mongodb::ClientSession,
) -> ApiResult<ReturnModel> {
    let invoices_col = state.db.db.collection::<mongodb::bson::Document>("Invoice");
    let invoice = invoices_col
        .find_one(doc! { "_id": &body.invoice_id, "tenantId": &ctx.tenant_id })
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Invoice not found".to_string()))?;

    let sale_id = invoice
        .get_str("saleId")
        .map_err(|_| ApiError::BadRequest("Invoice has no linked sale".to_string()))?
        .to_string();

    // What the sale actually sold, per product, at the price it was sold for.
    let sale_items_col = state.db.db.collection::<mongodb::bson::Document>("SaleItem");
    let mut sold_cursor = sale_items_col
        .find(doc! { "saleId": &sale_id })
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?;

    let mut sold: std::collections::HashMap<String, (i32, Decimal)> = std::collections::HashMap::new();
    while sold_cursor.advance(&mut *session).await.map_err(ApiError::Database)? {
        let item = sold_cursor.deserialize_current().map_err(ApiError::Database)?;
        let product_id = item.get_str("productId").unwrap_or_default().to_string();
        let quantity = crate::routes::sales::stock_quantity(&item);
        let price = item
            .get_str("price")
            .ok()
            .and_then(|p| p.parse::<Decimal>().ok())
            .unwrap_or_default();
        let entry = sold.entry(product_id).or_insert((0, price));
        entry.0 += quantity;
    }

    // What has already come back on this invoice.
    let returns_col = state.db.db.collection::<ReturnModel>("Return");
    let mut existing_cursor = returns_col
        .find(doc! { "invoiceId": &body.invoice_id, "tenantId": &ctx.tenant_id })
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?;
    let mut return_ids: Vec<String> = Vec::new();
    while existing_cursor.advance(&mut *session).await.map_err(ApiError::Database)? {
        let existing = existing_cursor.deserialize_current().map_err(ApiError::Database)?;
        return_ids.push(existing.id);
    }

    let return_items_col = state.db.db.collection::<mongodb::bson::Document>("ReturnItem");
    let mut returned: std::collections::HashMap<String, i32> = std::collections::HashMap::new();
    if !return_ids.is_empty() {
        let mut returned_cursor = return_items_col
            .find(doc! { "returnId": { "$in": &return_ids } })
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?;
        while returned_cursor.advance(&mut *session).await.map_err(ApiError::Database)? {
            let item = returned_cursor.deserialize_current().map_err(ApiError::Database)?;
            let product_id = item.get_str("productId").unwrap_or_default().to_string();
            *returned.entry(product_id).or_insert(0) += crate::routes::sales::stock_quantity(&item);
        }
    }

    let mut lines: Vec<(String, i32, Decimal)> = Vec::new();
    let mut items_total = Decimal::ZERO;
    for item in &body.items {
        if item.quantity <= 0 {
            return Err(ApiError::BadRequest("Quantity must be positive".to_string()));
        }

        let (sold_quantity, unit_price) = sold
            .get(&item.product_id)
            .copied()
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Product {} is not part of invoice {}",
                    item.product_id, body.invoice_id
                ))
            })?;

        let already = *returned.get(&item.product_id).unwrap_or(&0);
        let remaining = sold_quantity - already;
        if item.quantity > remaining {
            return Err(ApiError::BadRequest(format!(
                "Cannot return {} of product {}: {} left to return on this invoice",
                item.quantity, item.product_id, remaining
            )));
        }

        items_total += unit_price * Decimal::from(item.quantity);
        lines.push((item.product_id.clone(), item.quantity, unit_price));
    }

    let refund_amount = items_total;
    let number = crate::routes::sales::next_sequence(
        state,
        session,
        &format!("return-{}", ctx.tenant_id),
    )
    .await?;

    let year = chrono::Utc::now().format("%Y").to_string();
    let token = format!("RET-{}-{:04}", year, number);
    let return_id = crate::routes::auth_routes::generate_cuid_public();

    let return_obj = ReturnModel {
        id: return_id.clone(),
        token,
        invoice_id: body.invoice_id.clone(),
        tenant_id: ctx.tenant_id.clone(),
        return_type: body.return_type.clone(),
        reason: body.reason.clone(),
        notes: body.notes.clone(),
        items_total: items_total.to_string(),
        discount_share: "0".to_string(),
        refund_amount: refund_amount.to_string(),
        status: "COMPLETED".to_string(),
        payment_type: crate::models::PaymentType::Cash,
        created_at: chrono::Utc::now().naive_utc().to_string(),
    };

    returns_col
        .insert_one(&return_obj)
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?;

    let stock_col = state.db.db.collection::<mongodb::bson::Document>("Stock");
    for (product_id, quantity, unit_price) in &lines {
        let item_id = crate::routes::auth_routes::generate_cuid_public();
        return_items_col
            .insert_one(doc! {
                "_id": item_id,
                "returnId": &return_id,
                "productId": product_id,
                "quantity": *quantity,
                "price": unit_price.to_string(),
                "cost": "0"
            })
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?;

        let stock_id = crate::routes::auth_routes::generate_cuid_public();
        stock_col
            .update_one(
                doc! {
                    "warehouseId": &body.warehouse_id,
                    "productId": product_id,
                    "tenantId": &ctx.tenant_id
                },
                doc! { "$inc": { "quantity": *quantity }, "$setOnInsert": { "_id": stock_id } },
            )
            .upsert(true)
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?;
    }

    Ok(return_obj)
}
