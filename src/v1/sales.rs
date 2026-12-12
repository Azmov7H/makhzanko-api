//! Sales: what left the shop, for how much, and at whose price.
//!
//! One sale is written in one transaction: the stock level comes down, a
//! movement is recorded against it, the sale header is numbered, and the lines
//! keep the price they were sold at. A sale that would take stock below zero is
//! refused, and nothing from it is stored.

use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::accounting;
use super::returns::SaleReturn;
use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/sales", get(list_sales).post(create_sale))
        .route("/api/v1/sales/{id}", get(get_sale))
        .route("/api/v1/sales/{id}/void", post(void_sale))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Sale {
    pub id: Uuid,
    pub number: i64,
    #[serde(rename = "customerId")]
    pub customer_id: Option<Uuid>,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    pub total: Decimal,
    /// True when the customer paid on the spot; false when they owe it.
    pub paid: bool,
    pub note: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    /// Set when the sale was cancelled; the row and its entry stay in the books.
    #[serde(rename = "voidedAt")]
    pub voided_at: Option<DateTime<Utc>>,
    #[serde(rename = "voidedReason")]
    pub voided_reason: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct SaleItem {
    pub id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
    #[serde(rename = "unitPrice")]
    pub unit_price: Decimal,
    #[serde(rename = "lineTotal")]
    pub line_total: Decimal,
}

#[derive(Serialize)]
pub struct SaleWithItems {
    #[serde(flatten)]
    pub sale: Sale,
    pub items: Vec<SaleItem>,
}

#[derive(Deserialize)]
pub struct CreateSaleRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "customerId")]
    pub customer_id: Option<Uuid>,
    /// Left out means paid, which is how every sale behaved before the flag.
    pub paid: Option<bool>,
    pub note: Option<String>,
    pub items: Vec<CreateSaleItem>,
}

#[derive(Deserialize)]
pub struct CreateSaleItem {
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
    /// Left out means the product's current price.
    #[serde(rename = "unitPrice")]
    pub unit_price: Option<Decimal>,
}

const SALE_COLUMNS: &str =
    "id, number, customer_id, warehouse_id, total, paid, note, created_at, voided_at, voided_reason";

/// How a shopkeeper finds the sale a customer is holding a bag from: by who
/// bought it, or by what it was and roughly when. An invoice number is the one
/// thing they do not have at that moment.
#[derive(Deserialize)]
pub struct ListSalesQuery {
    #[serde(rename = "customerId")]
    pub customer_id: Option<Uuid>,
    #[serde(rename = "productId")]
    pub product_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

/// A sale with what has already come back from it, so the list can say that
/// part of a sale was returned instead of looking untouched.
#[derive(Serialize)]
pub struct SaleWithReturned {
    #[serde(flatten)]
    pub sale: Sale,
    #[serde(rename = "returnedTotal")]
    pub returned_total: Decimal,
}

async fn list_sales(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListSalesQuery>,
) -> ApiResult<Json<Vec<SaleWithReturned>>> {
    let rows = sqlx::query_as::<_, Sale>(&format!(
        "select {SALE_COLUMNS} from sales s \
         where s.tenant_id = $1 \
           and ($2::uuid is null or s.customer_id = $2) \
           and ($3::uuid is null or exists ( \
                select 1 from sale_items i where i.sale_id = s.id and i.product_id = $3)) \
           and ($4::date is null or s.created_at::date >= $4::date) \
           and ($5::date is null or s.created_at::date <= $5::date) \
         order by s.created_at desc limit 100"
    ))
    .bind(user.tenant_id)
    .bind(query.customer_id)
    .bind(query.product_id)
    .bind(query.from)
    .bind(query.to)
    .fetch_all(&state.pg)
    .await?;

    let sums: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "select sale_id, sum(total) from sale_returns where tenant_id = $1 group by sale_id",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;
    let returned: std::collections::HashMap<Uuid, Decimal> = sums.into_iter().collect();

    let rows = rows
        .into_iter()
        .map(|sale| SaleWithReturned {
            returned_total: returned.get(&sale.id).copied().unwrap_or_default(),
            sale,
        })
        .collect();

    Ok(Json(rows))
}

/// A sale line as the sale page needs it: what was sold and how much of it has
/// already come back.
#[derive(Serialize, sqlx::FromRow)]
pub struct SaleItemReturned {
    pub id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
    #[serde(rename = "unitPrice")]
    pub unit_price: Decimal,
    #[serde(rename = "lineTotal")]
    pub line_total: Decimal,
    #[serde(rename = "returnedQuantity")]
    pub returned_quantity: Decimal,
}

/// One sale, its lines with what came back on each, and the returns themselves,
/// so the shopkeeper standing at a sale can see that part of it was returned.
#[derive(Serialize)]
pub struct SaleDetail {
    #[serde(flatten)]
    pub sale: Sale,
    pub items: Vec<SaleItemReturned>,
    pub returns: Vec<SaleReturn>,
}

async fn get_sale(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<SaleDetail>> {
    let sale = sqlx::query_as::<_, Sale>(&format!(
        "select {SALE_COLUMNS} from sales where id = $1 and tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("sale not found".to_string()))?;

    let items = sqlx::query_as::<_, SaleItemReturned>(
        "select si.id, si.product_id, si.quantity, si.unit_price, si.line_total, \
                coalesce(sum(ri.quantity), 0) as returned_quantity \
         from sale_items si \
         left join sale_return_items ri on ri.sale_item_id = si.id \
         where si.sale_id = $1 \
         group by si.id, si.product_id, si.quantity, si.unit_price, si.line_total \
         order by si.id",
    )
    .bind(sale.id)
    .fetch_all(&state.pg)
    .await?;

    let returns = sqlx::query_as::<_, SaleReturn>(
        "select id, number, sale_id, total, credited, cash, method, reason, created_at \
         from sale_returns where sale_id = $1 order by created_at",
    )
    .bind(sale.id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(SaleDetail { sale, items, returns }))
}

async fn items_of(pool: &sqlx::PgPool, sale_id: Uuid) -> ApiResult<Vec<SaleItem>> {
    let items = sqlx::query_as::<_, SaleItem>(
        "select id, product_id, quantity, unit_price, line_total \
         from sale_items where sale_id = $1 order by id",
    )
    .bind(sale_id)
    .fetch_all(pool)
    .await?;
    Ok(items)
}

async fn create_sale(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateSaleRequest>,
) -> ApiResult<Json<SaleWithItems>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest(
            "a sale needs at least one item".to_string(),
        ));
    }

    let mut tx = state.pg.begin().await?;

    let warehouse: Option<(Uuid,)> =
        sqlx::query_as("select id from warehouses where id = $1 and tenant_id = $2")
            .bind(body.warehouse_id)
            .bind(user.tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    if warehouse.is_none() {
        return Err(ApiError::NotFound("warehouse not found".to_string()));
    }

    if let Some(customer_id) = body.customer_id {
        let customer: Option<(Uuid,)> =
            sqlx::query_as("select id from customers where id = $1 and tenant_id = $2")
                .bind(customer_id)
                .bind(user.tenant_id)
                .fetch_optional(&mut *tx)
                .await?;
        if customer.is_none() {
            return Err(ApiError::NotFound("customer not found".to_string()));
        }
    }

    // Number the sale inside its tenant. The unique (tenant_id, number) index
    // is the backstop if two sales are created at the same instant.
    let (number,): (i64,) =
        sqlx::query_as("select coalesce(max(number), 0) + 1 from sales where tenant_id = $1")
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

        let product: Option<(Decimal, String)> =
            sqlx::query_as("select price, sku from products where id = $1 and tenant_id = $2")
                .bind(item.product_id)
                .bind(user.tenant_id)
                .fetch_optional(&mut *tx)
                .await?;
        let (listed, sku) = match product {
            Some((price, sku)) => (price, sku),
            None => {
                return Err(ApiError::NotFound(format!(
                    "product {} not found",
                    item.product_id
                )))
            }
        };

        let unit_price = item.unit_price.unwrap_or(listed);
        if unit_price < Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "a unit price cannot be negative".to_string(),
            ));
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
        let next = current - item.quantity;
        if next < Decimal::ZERO {
            // Name the product the way the shop names it, not by its id: this
            // message is shown to the person at the counter.
            return Err(ApiError::BadRequest(format!(
                "only {current} of {sku} in stock"
            )));
        }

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
             values ($1, $2, $3, $4, 'sale', $5, $6)",
        )
        .bind(user.tenant_id)
        .bind(body.warehouse_id)
        .bind(item.product_id)
        .bind(-item.quantity)
        .bind(format!("sale #{number}"))
        .bind(user.id)
        .execute(&mut *tx)
        .await?;

        let line_total = (item.quantity * unit_price).round_dp(2);
        total += line_total;
        lines.push((item.product_id, item.quantity, unit_price, line_total));
    }

    let paid = body.paid.unwrap_or(true);

    let sale = sqlx::query_as::<_, Sale>(&format!(
        "insert into sales (tenant_id, customer_id, warehouse_id, number, total, paid, note, created_by) \
         values ($1, $2, $3, $4, $5, $6, $7, $8) \
         returning {SALE_COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(body.customer_id)
    .bind(body.warehouse_id)
    .bind(number)
    .bind(total)
    .bind(paid)
    .bind(body.note.as_deref())
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let mut items = Vec::new();
    for (product_id, quantity, unit_price, line_total) in lines {
        let item = sqlx::query_as::<_, SaleItem>(
            "insert into sale_items (sale_id, product_id, quantity, unit_price, line_total) \
             values ($1, $2, $3, $4, $5) \
             returning id, product_id, quantity, unit_price, line_total",
        )
        .bind(sale.id)
        .bind(product_id)
        .bind(quantity)
        .bind(unit_price)
        .bind(line_total)
        .fetch_one(&mut *tx)
        .await?;
        items.push(item);
    }

    // The sale is money earned. Paid on the spot goes to the drawer; on credit
    // it becomes what the customer owes. Same transaction as the sale.
    if total > Decimal::ZERO {
        let memo = format!("بيع #{number}");
        let debit_account = if paid { accounting::CASH } else { accounting::CUSTOMERS };
        accounting::post(
            &mut tx,
            user.tenant_id,
            Utc::now().date_naive(),
            &memo,
            "sale",
            Some(sale.id),
            Some(user.id),
            &[
                accounting::Posting::debit(debit_account, total, &memo),
                accounting::Posting::credit(accounting::SALES, total, &memo),
            ],
        )
        .await?;
    }

    tx.commit().await?;

    Ok(Json(SaleWithItems { sale, items }))
}

#[derive(Deserialize)]
pub struct VoidRequest {
    pub reason: Option<String>,
}

/// Cancel a sale without erasing it. The stock comes back, the row is marked
/// with the time and reason, and the entry that booked the sale is reversed in
/// the journal, so the books show both the sale and its undoing.
async fn void_sale(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    body: Option<Json<VoidRequest>>,
) -> ApiResult<Json<Sale>> {
    let reason = body.and_then(|Json(body)| body.reason);
    let mut tx = state.pg.begin().await?;

    let sale = sqlx::query_as::<_, Sale>(&format!(
        "select {SALE_COLUMNS} from sales where id = $1 and tenant_id = $2 for update"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound("sale not found".to_string()))?;

    if sale.voided_at.is_some() {
        return Err(ApiError::Conflict("sale already voided".to_string()));
    }

    let items = sqlx::query_as::<_, SaleItem>(
        "select id, product_id, quantity, unit_price, line_total from sale_items where sale_id = $1",
    )
    .bind(sale.id)
    .fetch_all(&mut *tx)
    .await?;

    // The goods came back to the shelf.
    for item in &items {
        let current: Option<(Decimal,)> = sqlx::query_as(
            "select quantity from stock_levels \
             where warehouse_id = $1 and product_id = $2 for update",
        )
        .bind(sale.warehouse_id)
        .bind(item.product_id)
        .fetch_optional(&mut *tx)
        .await?;
        let current = current.map(|(quantity,)| quantity).unwrap_or_default();

        sqlx::query(
            "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
             on conflict (warehouse_id, product_id) \
             do update set quantity = $3, updated_at = now()",
        )
        .bind(sale.warehouse_id)
        .bind(item.product_id)
        .bind(current + item.quantity)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "insert into stock_movements \
                (tenant_id, warehouse_id, product_id, delta, reason, note, created_by) \
             values ($1, $2, $3, $4, 'sale_void', $5, $6)",
        )
        .bind(user.tenant_id)
        .bind(sale.warehouse_id)
        .bind(item.product_id)
        .bind(item.quantity)
        .bind(format!("void sale #{}", sale.number))
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    }

    // Only a sale that was booked has something to reverse. A sale from before
    // the journal existed leaves nothing to undo there.
    let booked: Option<(Uuid,)> = sqlx::query_as(
        "select id from journal_entries where tenant_id = $1 and source = 'sale' and source_id = $2",
    )
    .bind(user.tenant_id)
    .bind(sale.id)
    .fetch_optional(&mut *tx)
    .await?;

    if sale.total > Decimal::ZERO && booked.is_some() {
        let memo = format!("إلغاء بيع #{}", sale.number);
        let credit_account = if sale.paid {
            accounting::CASH
        } else {
            accounting::CUSTOMERS
        };
        accounting::post(
            &mut tx,
            user.tenant_id,
            Utc::now().date_naive(),
            &memo,
            "sale_void",
            Some(sale.id),
            Some(user.id),
            &[
                accounting::Posting::debit(accounting::SALES, sale.total, &memo),
                accounting::Posting::credit(credit_account, sale.total, &memo),
            ],
        )
        .await?;
    }

    let voided = sqlx::query_as::<_, Sale>(&format!(
        "update sales set voided_at = now(), voided_reason = $3 \
         where id = $1 and tenant_id = $2 returning {SALE_COLUMNS}"
    ))
    .bind(sale.id)
    .bind(user.tenant_id)
    .bind(reason.as_deref())
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(Json(voided))
}
