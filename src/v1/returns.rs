//! Returns: what came back from a sale, why, and how it was settled.
//!
//! A return is its own document, never an edit of the sale. It points at the
//! sale and at the exact lines that came back, keeps the price they were sold
//! at, puts the stock back into the warehouse the sale left from, and settles
//! the money in one of two ways: against what the customer still owes on that
//! sale, or out of the till.
//!
//! Credit can never cancel more debt than the sale left unpaid, so a return
//! that is larger than the remaining debt pays the difference in cash. There is
//! no store credit: the shop would have to track and honour it, and a half-built
//! ledger of promises is worse than none.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::accounting;
use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/returns", get(list_returns).post(create_return))
        .route("/api/v1/returns/{id}", get(get_return))
}

pub const RETURN_COLUMNS: &str =
    "id, number, sale_id, total, credited, cash, method, reason, created_at";

#[derive(Serialize, sqlx::FromRow)]
pub struct SaleReturn {
    pub id: Uuid,
    pub number: i64,
    #[serde(rename = "saleId")]
    pub sale_id: Uuid,
    pub total: Decimal,
    /// The part that cancelled what the customer still owed on this sale.
    pub credited: Decimal,
    /// The part that went back to the customer in cash.
    pub cash: Decimal,
    /// What the shopkeeper picked, "credit" or "cash". The two amounts above say
    /// what actually happened; this says what was asked for, so a credit return
    /// that ended partly in cash is still readable as one.
    pub method: String,
    pub reason: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ReturnItem {
    pub id: Uuid,
    #[serde(rename = "saleItemId")]
    pub sale_item_id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
    #[serde(rename = "unitPrice")]
    pub unit_price: Decimal,
    #[serde(rename = "lineTotal")]
    pub line_total: Decimal,
}

#[derive(Serialize)]
pub struct ReturnWithItems {
    #[serde(flatten)]
    pub ret: SaleReturn,
    pub items: Vec<ReturnItem>,
}

#[derive(Deserialize)]
pub struct ListReturnsQuery {
    #[serde(rename = "saleId")]
    pub sale_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub struct CreateReturnRequest {
    #[serde(rename = "saleId")]
    pub sale_id: Uuid,
    /// "credit" cancels what is still owed first and pays any remainder in cash;
    /// "cash" pays the whole return out of the till. There is no default.
    pub method: String,
    pub reason: Option<String>,
    pub items: Vec<CreateReturnItem>,
}

#[derive(Deserialize)]
pub struct CreateReturnItem {
    #[serde(rename = "saleItemId")]
    pub sale_item_id: Uuid,
    pub quantity: Decimal,
}

/// The sale as a return needs it: what it was worth, whether it was paid, and
/// which warehouse the goods have to go back to.
#[derive(sqlx::FromRow)]
struct SaleForReturn {
    id: Uuid,
    number: i64,
    warehouse_id: Uuid,
    total: Decimal,
    paid: bool,
    voided_at: Option<DateTime<Utc>>,
}

async fn list_returns(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListReturnsQuery>,
) -> ApiResult<Json<Vec<SaleReturn>>> {
    let rows = sqlx::query_as::<_, SaleReturn>(&format!(
        "select {RETURN_COLUMNS} from sale_returns \
         where tenant_id = $1 and ($2::uuid is null or sale_id = $2) \
         order by created_at desc limit 100"
    ))
    .bind(user.tenant_id)
    .bind(query.sale_id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(rows))
}

async fn get_return(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ReturnWithItems>> {
    let ret = sqlx::query_as::<_, SaleReturn>(&format!(
        "select {RETURN_COLUMNS} from sale_returns where id = $1 and tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("return not found".to_string()))?;

    let items = sqlx::query_as::<_, ReturnItem>(
        "select id, sale_item_id, product_id, quantity, unit_price, line_total \
         from sale_return_items where return_id = $1 order by id",
    )
    .bind(ret.id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(ReturnWithItems { ret, items }))
}

/// Record what came back. Everything happens in one transaction: the return, its
/// lines, the stock going back, the movement that explains it, the journal entry
/// and the cash out. A return without its stock, or without its entry, cannot
/// exist.
async fn create_return(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateReturnRequest>,
) -> ApiResult<Json<ReturnWithItems>> {
    if body.items.is_empty() {
        return Err(ApiError::BadRequest(
            "a return needs at least one line".to_string(),
        ));
    }
    if body.method != "credit" && body.method != "cash" {
        return Err(ApiError::BadRequest(
            "a return is settled against what is owed or in cash".to_string(),
        ));
    }
    for item in &body.items {
        if item.quantity <= Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "every line needs a positive quantity".to_string(),
            ));
        }
    }

    let mut tx = state.pg.begin().await?;

    let sale = sqlx::query_as::<_, SaleForReturn>(
        "select id, number, warehouse_id, total, paid, voided_at from sales \
         where id = $1 and tenant_id = $2 for update",
    )
    .bind(body.sale_id)
    .bind(user.tenant_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound("sale not found".to_string()))?;

    if sale.voided_at.is_some() {
        return Err(ApiError::Conflict(
            "a cancelled sale cannot be returned against".to_string(),
        ));
    }

    let (number,): (i64,) = sqlx::query_as(
        "select coalesce(max(number), 0) + 1 from sale_returns where tenant_id = $1",
    )
    .bind(user.tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    let mut total = Decimal::ZERO;
    let mut lines = Vec::new();

    for item in &body.items {
        let sold: Option<(Uuid, Decimal, Decimal)> = sqlx::query_as(
            "select product_id, quantity, unit_price from sale_items \
             where id = $1 and sale_id = $2",
        )
        .bind(item.sale_item_id)
        .bind(sale.id)
        .fetch_optional(&mut *tx)
        .await?;

        let (product_id, sold_quantity, unit_price) = match sold {
            Some(row) => row,
            None => {
                return Err(ApiError::NotFound(format!(
                    "sale line {} is not on this sale",
                    item.sale_item_id
                )))
            }
        };

        let (already,): (Decimal,) = sqlx::query_as(
            "select coalesce(sum(quantity), 0) from sale_return_items where sale_item_id = $1",
        )
        .bind(item.sale_item_id)
        .fetch_one(&mut *tx)
        .await?;

        let left = sold_quantity - already;
        if item.quantity > left {
            return Err(ApiError::BadRequest(format!(
                "only {left} of that line can still come back"
            )));
        }

        // The price is the one it was sold at, never retyped, so a return can
        // not be worth something the sale never was.
        let line_total = (item.quantity * unit_price).round_dp(2);
        total += line_total;
        lines.push((item.sale_item_id, product_id, item.quantity, unit_price, line_total));
    }

    // What the sale still leaves unpaid is what a credit can cancel.
    let unpaid = if sale.paid { Decimal::ZERO } else { sale.total };
    let (already_credited,): (Decimal,) =
        sqlx::query_as("select coalesce(sum(credited), 0) from sale_returns where sale_id = $1")
            .bind(sale.id)
            .fetch_one(&mut *tx)
            .await?;
    let debt_left = (unpaid - already_credited).max(Decimal::ZERO);

    let (credited, cash) = if body.method == "credit" {
        let credited = total.min(debt_left);
        (credited, total - credited)
    } else {
        (Decimal::ZERO, total)
    };

    let ret = sqlx::query_as::<_, SaleReturn>(&format!(
        "insert into sale_returns \
            (tenant_id, sale_id, number, total, credited, cash, method, reason, created_by) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         returning {RETURN_COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(sale.id)
    .bind(number)
    .bind(total)
    .bind(credited)
    .bind(cash)
    .bind(&body.method)
    .bind(body.reason.as_deref())
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    let reason = body.reason.as_deref().map(str::trim).filter(|text| !text.is_empty());

    let mut items = Vec::new();
    for (sale_item_id, product_id, quantity, unit_price, line_total) in lines {
        let item = sqlx::query_as::<_, ReturnItem>(
            "insert into sale_return_items \
                (return_id, sale_item_id, product_id, quantity, unit_price, line_total) \
             values ($1, $2, $3, $4, $5, $6) \
             returning id, sale_item_id, product_id, quantity, unit_price, line_total",
        )
        .bind(ret.id)
        .bind(sale_item_id)
        .bind(product_id)
        .bind(quantity)
        .bind(unit_price)
        .bind(line_total)
        .fetch_one(&mut *tx)
        .await?;

        // The goods go back on the shelf they left from. The reason rides on the
        // movement, so a damaged-goods bucket can be added later without anyone
        // re-entering what came back and why.
        let current: Option<(Decimal,)> = sqlx::query_as(
            "select quantity from stock_levels \
             where warehouse_id = $1 and product_id = $2 for update",
        )
        .bind(sale.warehouse_id)
        .bind(product_id)
        .fetch_optional(&mut *tx)
        .await?;
        let current = current.map(|(quantity,)| quantity).unwrap_or_default();

        sqlx::query(
            "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
             on conflict (warehouse_id, product_id) \
             do update set quantity = $3, updated_at = now()",
        )
        .bind(sale.warehouse_id)
        .bind(product_id)
        .bind(current + quantity)
        .execute(&mut *tx)
        .await?;

        let note = match reason {
            Some(text) => format!("مرتجع بيع #{}: {}", sale.number, text),
            None => format!("مرتجع بيع #{}", sale.number),
        };

        sqlx::query(
            "insert into stock_movements \
                (tenant_id, warehouse_id, product_id, delta, reason, note, created_by) \
             values ($1, $2, $3, $4, 'sale_return', $5, $6)",
        )
        .bind(user.tenant_id)
        .bind(sale.warehouse_id)
        .bind(product_id)
        .bind(quantity)
        .bind(&note)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;

        items.push(item);
    }

    // Revenue comes down by what came back. The other side is the debt that is
    // no longer owed plus the cash that left the till.
    if total > Decimal::ZERO {
        let memo = format!("مرتجع بيع #{}", sale.number);
        let mut postings = vec![accounting::Posting::debit(accounting::SALES, total, &memo)];
        if credited > Decimal::ZERO {
            postings.push(accounting::Posting::credit(
                accounting::CUSTOMERS,
                credited,
                &memo,
            ));
        }
        if cash > Decimal::ZERO {
            postings.push(accounting::Posting::credit(accounting::CASH, cash, &memo));
        }

        accounting::post(
            &mut tx,
            user.tenant_id,
            Utc::now().date_naive(),
            &memo,
            "sale_return",
            Some(ret.id),
            Some(user.id),
            &postings,
        )
        .await?;
    }

    // Cash that goes back to a customer leaves the drawer, and the drawer is
    // summed from its own movements, so the refund is written there too.
    if cash > Decimal::ZERO {
        sqlx::query(
            "insert into cash_movements \
                (tenant_id, direction, amount, description, moved_at, created_by) \
             values ($1, 'out', $2, $3, current_date, $4)",
        )
        .bind(user.tenant_id)
        .bind(cash)
        .bind(format!("مرتجع بيع #{}", sale.number))
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    Ok(Json(ReturnWithItems { ret, items }))
}
