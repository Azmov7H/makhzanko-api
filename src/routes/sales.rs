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
use crate::models::{Sale, PaymentType};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/sales", get(list_sales).post(create_sale))
        .route("/api/sales/{id}", get(get_sale))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateSaleItemRequest {
    #[serde(rename = "productId")]
    pub product_id: String,
    pub quantity: i32,
    pub price: f64,
}

#[derive(Deserialize)]
pub struct CreateSaleRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: String,
    pub items: Vec<CreateSaleItemRequest>,
    #[serde(rename = "customerId")]
    pub customer_id: Option<String>,
    #[serde(rename = "customerName")]
    pub customer_name: Option<String>,
    #[serde(rename = "discountType")]
    pub discount_type: Option<String>,
    #[serde(rename = "discountValue")]
    pub discount_value: Option<f64>,
    #[serde(rename = "paymentType")]
    pub payment_type: Option<String>,
}

async fn list_sales(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Sale>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let sales_col = state.db.db.collection::<Sale>("Sale");
    let mut cursor = sales_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "date": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut sales = Vec::new();
    while let Ok(Some(sale)) = cursor.try_next().await {
        sales.push(sale);
    }

    Ok(Json(sales))
}

async fn get_sale(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Sale>> {
    let sales_col = state.db.db.collection::<Sale>("Sale");
    let sale = sales_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Sale not found".to_string()))?;

    Ok(Json(sale))
}

async fn create_sale(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateSaleRequest>,
) -> ApiResult<Json<Sale>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest("No items in sale".to_string()));
    }

    let payment_type_str = body.payment_type.unwrap_or_else(|| "CASH".to_string());
    if payment_type_str == "DEFERRED" && ctx.role != "OWNER" {
        let users_col = state.db.db.collection::<crate::models::User>("User");
        let user = users_col.find_one(doc! { "_id": &ctx.user_id }).await.map_err(ApiError::Database)?;
        if let Some(u) = user {
            if !u.can_deferred {
                return Err(ApiError::Forbidden);
            }
        } else {
            return Err(ApiError::Forbidden);
        }
    }

    let payment_type = match payment_type_str.as_str() {
        "CASH" => PaymentType::Cash,
        "BANK_TRANSFER" | "BANK" => PaymentType::BankTransfer,
        "DEFERRED" => PaymentType::Deferred,
        _ => PaymentType::Cash,
    };

    let sales_col = state.db.db.collection::<Sale>("Sale");

    let last_sale = sales_col
        .find_one(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "number": -1 })
        .await
        .map_err(ApiError::Database)?;
        
    let next_number = last_sale.map(|s| s.number).unwrap_or(0) + 1;

    let mut subtotal = 0.0;
    for item in &body.items {
        subtotal += item.price * (item.quantity as f64);
    }

    let mut discount_amount = 0.0;
    if let (Some(dtype), Some(dval)) = (&body.discount_type, body.discount_value) {
        if dtype == "percentage" {
            discount_amount = (subtotal * dval) / 100.0;
        } else if dtype == "fixed" {
            discount_amount = dval.min(subtotal);
        }
    }

    let total = subtotal - discount_amount;
    let amount_paid = if payment_type_str == "DEFERRED" { 0.0 } else { total };

    let sale_id = crate::routes::auth_routes::generate_cuid_public();

    let sale = Sale {
        id: sale_id.clone(),
        number: next_number,
        total: Decimal::from_f64_retain(total).unwrap_or_default(),
        status: "COMPLETED".to_string(),
        date: chrono::Utc::now().naive_utc(),
        user_id: ctx.user_id.clone(),
        tenant_id: ctx.tenant_id.clone(),
        customer_id: body.customer_id.clone(),
        amount_paid: Decimal::from_f64_retain(amount_paid).unwrap_or_default(),
        payment_type,
    };

    sales_col.insert_one(&sale).await.map_err(ApiError::Database)?;

    let products_col = state.db.db.collection::<crate::models::Product>("Product");
    let sale_items_col = state.db.db.collection::<mongodb::bson::Document>("SaleItem");
    let stock_col = state.db.db.collection::<mongodb::bson::Document>("Stock");

    for item in &body.items {
        let item_id = crate::routes::auth_routes::generate_cuid_public();
        
        let product = products_col
            .find_one(doc! { "_id": &item.product_id, "tenantId": &ctx.tenant_id })
            .await
            .map_err(ApiError::Database)?;
            
        let cost = product.map(|p| p.cost.to_string()).unwrap_or_else(|| "0".to_string());

        sale_items_col.insert_one(doc! {
            "_id": item_id,
            "quantity": item.quantity,
            "price": item.price.to_string(),
            "cost": cost,
            "productId": &item.product_id,
            "saleId": &sale_id
        }).await.map_err(ApiError::Database)?;

        // Update stock
        let stock_id = crate::routes::auth_routes::generate_cuid_public();
        stock_col.update_one(
            doc! { "warehouseId": &body.warehouse_id, "productId": &item.product_id, "tenantId": &ctx.tenant_id },
            doc! { "$inc": { "quantity": -item.quantity }, "$setOnInsert": { "_id": stock_id } }
        )
        .upsert(true)
        .await
        .map_err(ApiError::Database)?;
    }

    let invoice_col = state.db.db.collection::<mongodb::bson::Document>("Invoice");
    let year = chrono::Utc::now().format("%Y").to_string();
    let padded_num = format!("{:04}", next_number);
    let token = format!("INV-{}-{}", year, padded_num);
    
    let invoice_id = crate::routes::auth_routes::generate_cuid_public();
    let now_str = chrono::Utc::now().naive_utc().to_string();
    
    let subtotal_str = Decimal::from_f64_retain(subtotal).unwrap_or_default().to_string();
    let discount_val_str = body.discount_value.map(|v| Decimal::from_f64_retain(v).unwrap_or_default().to_string());
    
    let mut invoice_doc = doc! {
        "_id": invoice_id,
        "jsonSnapshot": { "saleId": &sale_id, "amount": total },
        "saleId": &sale_id,
        "tenantId": &ctx.tenant_id,
        "createdAt": &now_str,
        "discountAmount": discount_amount.to_string(),
        "subtotal": subtotal_str,
        "token": token,
        "total": total.to_string(),
        "updatedAt": &now_str,
        "status": "COMPLETED"
    };

    if let Some(cname) = &body.customer_name {
        invoice_doc.insert("customerName", cname);
    }
    if let Some(dtype) = &body.discount_type {
        invoice_doc.insert("discountType", dtype);
    }
    if let Some(dval_str) = discount_val_str {
        invoice_doc.insert("discountValue", dval_str);
    }

    invoice_col.insert_one(invoice_doc).await.map_err(ApiError::Database)?;

    Ok(Json(sale))
}
