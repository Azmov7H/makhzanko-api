//! Purchases: what a shop bought from a supplier, and what it cost.
//!
//! One purchase is written in one transaction: the stock level goes up, a
//! movement records why, and the lines keep the cost they were bought at.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::accounting;
use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/purchases", get(list_purchases).post(create_purchase))
        .route("/api/v1/purchases/{id}", get(get_purchase))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Purchase {
    pub id: Uuid,
    pub number: i64,
    #[serde(rename = "supplierId")]
    pub supplier_id: Uuid,
    #[serde(rename = "supplierName")]
    pub supplier_name: String,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    pub total: Decimal,
    /// True when the shop paid the supplier on the spot; false when it owes it.
    pub paid: bool,
    #[serde(rename = "purchasedAt")]
    pub purchased_at: NaiveDate,
    pub note: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct PurchaseItem {
    pub id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    #[serde(rename = "productName")]
    pub product_name: String,
    pub sku: String,
    pub quantity: Decimal,
    #[serde(rename = "unitCost")]
    pub unit_cost: Decimal,
    #[serde(rename = "lineTotal")]
    pub line_total: Decimal,
}

#[derive(Serialize)]
pub struct PurchaseWithItems {
    pub purchase: Purchase,
    pub items: Vec<PurchaseItem>,
}

#[derive(Deserialize)]
pub struct ListPurchasesQuery {
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct CreatePurchaseLine {
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
    #[serde(rename = "unitCost")]
    pub unit_cost: Decimal,
}

#[derive(Deserialize)]
pub struct CreatePurchaseRequest {
    #[serde(rename = "supplierId")]
    pub supplier_id: Uuid,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "purchasedAt")]
    pub purchased_at: Option<NaiveDate>,
    /// Left out means paid, which is how every purchase behaved before the flag.
    pub paid: Option<bool>,
    pub note: Option<String>,
    pub items: Vec<CreatePurchaseLine>,
}

const PURCHASE_COLUMNS: &str = "p.id, p.number, p.supplier_id, s.name as supplier_name, \
     p.warehouse_id, p.total, p.paid, p.purchased_at, p.note, p.created_at";

async fn list_purchases(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListPurchasesQuery>,
) -> ApiResult<Json<Vec<Purchase>>> {
    let rows = sqlx::query_as::<_, Purchase>(&format!(
        "select {PURCHASE_COLUMNS} from purchases p \
         join suppliers s on s.id = p.supplier_id \
         where p.tenant_id = $1 and ($2::uuid is null or p.supplier_id = $2) \
         order by p.created_at desc limit 100"
    ))
    .bind(user.tenant_id)
    .bind(query.supplier_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn get_purchase(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<PurchaseWithItems>> {
    let purchase = sqlx::query_as::<_, Purchase>(&format!(
        "select {PURCHASE_COLUMNS} from purchases p \
         join suppliers s on s.id = p.supplier_id \
         where p.id = $1 and p.tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("purchase not found".to_string()))?;

    let items = sqlx::query_as::<_, PurchaseItem>(
        "select pi.id, pi.product_id, pr.name as product_name, pr.sku, \
                pi.quantity, pi.unit_cost, pi.line_total \
         from purchase_items pi \
         join products pr on pr.id = pi.product_id \
         where pi.purchase_id = $1 \
         order by pi.id",
    )
    .bind(id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(PurchaseWithItems { purchase, items }))
}

async fn create_purchase(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreatePurchaseRequest>,
) -> ApiResult<Json<PurchaseWithItems>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest(
            "a purchase needs at least one line".to_string(),
        ));
    }

    let mut tx = state.pg.begin().await?;

    let supplier: Option<(Uuid,)> =
        sqlx::query_as("select id from suppliers where id = $1 and tenant_id = $2")
            .bind(body.supplier_id)
            .bind(user.tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    if supplier.is_none() {
        return Err(ApiError::NotFound("supplier not found".to_string()));
    }

    let warehouse: Option<(Uuid,)> =
        sqlx::query_as("select id from warehouses where id = $1 and tenant_id = $2")
            .bind(body.warehouse_id)
            .bind(user.tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    if warehouse.is_none() {
        return Err(ApiError::NotFound("warehouse not found".to_string()));
    }

    // Number the purchase inside its tenant. The unique (tenant_id, number)
    // index is the backstop if two purchases are created at the same instant.
    let (number,): (i64,) =
        sqlx::query_as("select coalesce(max(number), 0) + 1 from purchases where tenant_id = $1")
            .bind(user.tenant_id)
            .fetch_one(&mut *tx)
            .await?;

    let mut total = Decimal::ZERO;
    let mut lines = Vec::new();

    for item in &body.items {
        if item.quantity <= Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "every line needs a positive quantity".to_string(),
            ));
        }
        if item.unit_cost < Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "a unit cost cannot be negative".to_string(),
            ));
        }

        let product: Option<(String,)> =
            sqlx::query_as("select sku from products where id = $1 and tenant_id = $2")
                .bind(item.product_id)
                .bind(user.tenant_id)
                .fetch_optional(&mut *tx)
                .await?;
        if product.is_none() {
            return Err(ApiError::NotFound(format!(
                "product {} not found",
                item.product_id
            )));
        }

        // Lock the level row so a concurrent sale cannot read the same balance.
        let current: Option<(Decimal,)> = sqlx::query_as(
            "select quantity from stock_levels \
             where warehouse_id = $1 and product_id = $2 for update",
        )
        .bind(body.warehouse_id)
        .bind(item.product_id)
        .fetch_optional(&mut *tx)
        .await?;
        let current = current.map(|(quantity,)| quantity).unwrap_or_default();
        let next = current + item.quantity;

        sqlx::query(
            "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
             on conflict (warehouse_id, product_id) \
             do update set quantity = $3, updated_at = now()",
        )
        .bind(body.warehouse_id)
        .bind(item.product_id)
        .bind(next)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "insert into stock_movements \
                (tenant_id, warehouse_id, product_id, delta, reason, note, created_by) \
             values ($1, $2, $3, $4, 'purchase', $5, $6)",
        )
        .bind(user.tenant_id)
        .bind(body.warehouse_id)
        .bind(item.product_id)
        .bind(item.quantity)
        .bind(format!("purchase #{number}"))
        .bind(user.id)
        .execute(&mut *tx)
        .await?;

        let line_total = (item.quantity * item.unit_cost).round_dp(2);
        total += line_total;
        lines.push((item.product_id, item.quantity, item.unit_cost, line_total));
    }

    let note = body
        .note
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());

    let paid = body.paid.unwrap_or(true);

    let purchase = sqlx::query_as::<_, Purchase>(&format!(
        "with inserted as ( \
            insert into purchases \
                (tenant_id, supplier_id, warehouse_id, number, total, paid, purchased_at, note, created_by) \
            values ($1, $2, $3, $4, $5, $6, coalesce($7, current_date), $8, $9) \
            returning * \
         ) \
         select {PURCHASE_COLUMNS} from inserted p \
         join suppliers s on s.id = p.supplier_id"
    ))
    .bind(user.tenant_id)
    .bind(body.supplier_id)
    .bind(body.warehouse_id)
    .bind(number)
    .bind(total)
    .bind(paid)
    .bind(body.purchased_at)
    .bind(note)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let mut items = Vec::new();
    for (product_id, quantity, unit_cost, line_total) in lines {
        let item = sqlx::query_as::<_, PurchaseItem>(
            "with inserted as ( \
                insert into purchase_items \
                    (purchase_id, product_id, quantity, unit_cost, line_total) \
                values ($1, $2, $3, $4, $5) \
                returning * \
             ) \
             select i.id, i.product_id, pr.name as product_name, pr.sku, \
                    i.quantity, i.unit_cost, i.line_total \
             from inserted i join products pr on pr.id = i.product_id",
        )
        .bind(purchase.id)
        .bind(product_id)
        .bind(quantity)
        .bind(unit_cost)
        .bind(line_total)
        .fetch_one(&mut *tx)
        .await?;
        items.push(item);
    }

    // Stock came in. Paid on the spot leaves the drawer; on credit the supplier
    // is owed for it.
    if total > Decimal::ZERO {
        let memo = format!("شراء #{}", purchase.number);
        let credit_account = if paid { accounting::CASH } else { accounting::SUPPLIERS };
        accounting::post(
            &mut tx,
            user.tenant_id,
            purchase.purchased_at,
            &memo,
            "purchase",
            Some(purchase.id),
            Some(user.id),
            &[
                accounting::Posting::debit(accounting::STOCK, total, &memo),
                accounting::Posting::credit(credit_account, total, &memo),
            ],
        )
        .await?;
    }

    tx.commit().await?;

    Ok(Json(PurchaseWithItems { purchase, items }))
}
