use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, Bson, Document},
    options::ReturnDocument,
    ClientSession,
};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::{PaymentType, Sale};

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
    #[serde(default)]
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

/// Read a whole number out of a stored stock document, whatever numeric BSON type it used.
pub(crate) fn stock_quantity(stock: &Document) -> i32 {
    match stock.get("quantity") {
        Some(Bson::Int32(value)) => *value,
        Some(Bson::Int64(value)) => *value as i32,
        Some(Bson::Double(value)) => *value as i32,
        Some(Bson::Decimal128(value)) => value.to_string().parse::<f64>().unwrap_or(0.0) as i32,
        _ => 0,
    }
}

/// Allocate the next number in a per-tenant sequence inside the caller's transaction.
pub(crate) async fn next_sequence(
    state: &AppState,
    session: &mut ClientSession,
    key: &str,
) -> ApiResult<i32> {
    let counters = state.db.db.collection::<Document>("Counter");
    let updated = counters
        .find_one_and_update(doc! { "_id": key }, doc! { "$inc": { "seq": 1_i32 } })
        .upsert(true)
        .return_document(ReturnDocument::After)
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("counter {} did not return a value", key)))?;

    updated
        .get_i32("seq")
        .map_err(|_| ApiError::Internal(anyhow::anyhow!("counter {} has no seq field", key)))
}

async fn create_sale(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateSaleRequest>,
) -> ApiResult<Json<Sale>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest("No items in sale".to_string()));
    }

    let payment_type_str = body.payment_type.clone().unwrap_or_else(|| "CASH".to_string());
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

    let mut session = state
        .db
        .client
        .start_session()
        .await
        .map_err(ApiError::Database)?;
    session.start_transaction().await.map_err(ApiError::Database)?;

    match persist_sale(&state, &ctx, &body, payment_type, &payment_type_str, &mut session).await {
        Ok(sale) => {
            session.commit_transaction().await.map_err(ApiError::Database)?;
            Ok(Json(sale))
        }
        Err(err) => {
            let _ = session.abort_transaction().await;
            Err(err)
        }
    }
}

async fn persist_sale(
    state: &AppState,
    ctx: &TenantContext,
    body: &CreateSaleRequest,
    payment_type: PaymentType,
    payment_type_str: &str,
    session: &mut ClientSession,
) -> ApiResult<Sale> {
    let products_col = state.db.db.collection::<crate::models::Product>("Product");
    let stock_col = state.db.db.collection::<Document>("Stock");
    let sales_col = state.db.db.collection::<Sale>("Sale");
    let sale_items_col = state.db.db.collection::<Document>("SaleItem");
    let invoice_col = state.db.db.collection::<Document>("Invoice");

    // Prices and stock come from the database, never from the request body.
    let mut lines: Vec<(String, i32, Decimal, Decimal)> = Vec::new();
    for item in &body.items {
        if item.quantity <= 0 {
            return Err(ApiError::BadRequest("Quantity must be positive".to_string()));
        }

        let product = products_col
            .find_one(doc! { "_id": &item.product_id, "tenantId": &ctx.tenant_id })
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?
            .ok_or_else(|| ApiError::NotFound(format!("Product {} not found", item.product_id)))?;

        let stock = stock_col
            .find_one(doc! {
                "warehouseId": &body.warehouse_id,
                "productId": &item.product_id,
                "tenantId": &ctx.tenant_id
            })
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?;

        let available = stock.as_ref().map(stock_quantity).unwrap_or(0);
        if available < item.quantity {
            return Err(ApiError::BadRequest(format!(
                "Not enough stock for {}: available {}, requested {}",
                product.name, available, item.quantity
            )));
        }

        lines.push((item.product_id.clone(), item.quantity, product.price, product.cost));
    }

    let mut subtotal = Decimal::ZERO;
    for (_, quantity, price, _) in &lines {
        subtotal += *price * Decimal::from(*quantity);
    }

    let mut discount_amount = Decimal::ZERO;
    if let (Some(dtype), Some(dval)) = (&body.discount_type, body.discount_value) {
        let value = Decimal::from_f64_retain(dval).unwrap_or_default();
        if dtype == "percentage" {
            discount_amount = (subtotal * value) / Decimal::from(100);
        } else if dtype == "fixed" {
            discount_amount = value.min(subtotal);
        }
    }

    let total = subtotal - discount_amount;
    let amount_paid = if payment_type_str == "DEFERRED" {
        Decimal::ZERO
    } else {
        total
    };

    let number = next_sequence(state, session, &format!("sale-{}", ctx.tenant_id)).await?;

    let sale_id = crate::routes::auth_routes::generate_cuid_public();
    let sale = Sale {
        id: sale_id.clone(),
        number,
        total,
        status: "COMPLETED".to_string(),
        date: chrono::Utc::now().naive_utc(),
        user_id: ctx.user_id.clone(),
        tenant_id: ctx.tenant_id.clone(),
        customer_id: body.customer_id.clone(),
        amount_paid,
        payment_type,
    };

    sales_col
        .insert_one(&sale)
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?;

    for (product_id, quantity, price, cost) in &lines {
        let item_id = crate::routes::auth_routes::generate_cuid_public();
        sale_items_col
            .insert_one(doc! {
                "_id": item_id,
                "quantity": *quantity,
                "price": price.to_string(),
                "cost": cost.to_string(),
                "productId": product_id,
                "saleId": &sale_id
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
                doc! { "$inc": { "quantity": -*quantity }, "$setOnInsert": { "_id": stock_id } },
            )
            .upsert(true)
            .session(&mut *session)
            .await
            .map_err(ApiError::Database)?;
    }

    let year = chrono::Utc::now().format("%Y").to_string();
    let token = format!("INV-{}-{:04}", year, number);
    let invoice_id = crate::routes::auth_routes::generate_cuid_public();
    let now_str = chrono::Utc::now().naive_utc().to_string();

    let mut invoice_doc = doc! {
        "_id": invoice_id,
        "jsonSnapshot": { "saleId": &sale_id, "amount": total.to_string() },
        "saleId": &sale_id,
        "tenantId": &ctx.tenant_id,
        "createdAt": &now_str,
        "discountAmount": discount_amount.to_string(),
        "subtotal": subtotal.to_string(),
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
    if let Some(dval) = body.discount_value {
        invoice_doc.insert(
            "discountValue",
            Decimal::from_f64_retain(dval).unwrap_or_default().to_string(),
        );
    }

    invoice_col
        .insert_one(invoice_doc)
        .session(&mut *session)
        .await
        .map_err(ApiError::Database)?;

    Ok(sale)
}
