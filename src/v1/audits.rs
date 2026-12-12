//! Inventory counts: what the books say against what is actually on the shelf.
//!
//! A count is opened for one warehouse and snapshots the expected quantity of
//! every product that has a stock level there. From then on the expected numbers
//! are frozen, so the difference the shopkeeper signs off cannot change under him
//! while he is counting.
//!
//! Saving is a draft: the counted numbers are recorded and nothing on the shelf
//! moves. Closing is the sign-off, and that is the only moment stock changes, in
//! one transaction per line, with a movement that names the count. A closed count
//! cannot be edited or closed again.

use axum::{
    extract::{Path, State},
    routing::{get, patch, post},
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/audits", get(list_counts).post(open_count))
        .route("/api/v1/audits/{id}", get(get_count))
        .route("/api/v1/audits/{id}/lines", patch(save_lines))
        .route("/api/v1/audits/{id}/close", post(close_count))
}

const COUNT_COLUMNS: &str = "c.id, c.warehouse_id, w.name as warehouse_name, c.count_date, \
     c.note, c.created_at, c.closed_at, \
     count(l.id) as lines, \
     count(l.id) filter (where l.counted is not null and l.counted <> l.expected) as differences";

const COUNT_GROUP: &str = "group by c.id, c.warehouse_id, w.name, c.count_date, c.note, \
     c.created_at, c.closed_at";

#[derive(Serialize, sqlx::FromRow)]
pub struct Count {
    pub id: Uuid,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "warehouseName")]
    pub warehouse_name: String,
    #[serde(rename = "countDate")]
    pub count_date: NaiveDate,
    pub note: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    /// Null while the count is a draft. Set once it is signed off.
    #[serde(rename = "closedAt")]
    pub closed_at: Option<DateTime<Utc>>,
    /// How many products the count covers.
    pub lines: i64,
    /// How many of those were counted at a different number than the books said.
    pub differences: i64,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct CountLine {
    pub id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub sku: String,
    pub name: String,
    /// What the books expected when the count was opened.
    pub expected: Decimal,
    /// What was actually counted, or null if that line is still blank.
    pub counted: Option<Decimal>,
    /// Counted minus expected, once it has been counted. This is what the
    /// shopkeeper saw on the screen and signed off against.
    pub difference: Option<Decimal>,
    /// The stock on the shelf at the moment the count was closed, and the
    /// movement that was written for it. Stock can move while a count is open,
    /// so this is the honest adjustment and it is not always the difference.
    #[serde(rename = "liveAtClose")]
    pub live_at_close: Option<Decimal>,
    pub adjustment: Option<Decimal>,
}

#[derive(Serialize)]
pub struct CountDetail {
    #[serde(flatten)]
    pub count: Count,
    pub items: Vec<CountLine>,
}

#[derive(Deserialize)]
pub struct OpenCountRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    pub date: Option<NaiveDate>,
    pub note: Option<String>,
}

#[derive(Deserialize)]
pub struct SaveLinesRequest {
    pub lines: Vec<SaveLine>,
}

#[derive(Deserialize)]
pub struct SaveLine {
    #[serde(rename = "lineId")]
    pub line_id: Uuid,
    /// Null clears the line back to uncounted.
    pub counted: Option<Decimal>,
}

async fn list_counts(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<Count>>> {
    let rows = sqlx::query_as::<_, Count>(&format!(
        "select {COUNT_COLUMNS} from inventory_counts c \
         join warehouses w on w.id = c.warehouse_id \
         left join inventory_count_lines l on l.count_id = c.id \
         where c.tenant_id = $1 \
         {COUNT_GROUP} \
         order by c.created_at desc limit 100"
    ))
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(rows))
}

async fn get_count(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<CountDetail>> {
    let count = load_count(&state, user.tenant_id, id).await?;
    let items = lines_of(&state, id).await?;
    Ok(Json(CountDetail { count, items }))
}

/// Open a count for one warehouse: every product with a stock level there is
/// copied in with the quantity the books hold right now.
async fn open_count(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<OpenCountRequest>,
) -> ApiResult<Json<CountDetail>> {
    let warehouse: Option<(Uuid,)> =
        sqlx::query_as("select id from warehouses where id = $1 and tenant_id = $2")
            .bind(body.warehouse_id)
            .bind(user.tenant_id)
            .fetch_optional(&state.pg)
            .await?;
    if warehouse.is_none() {
        return Err(ApiError::NotFound("warehouse not found".to_string()));
    }

    let mut tx = state.pg.begin().await?;

    // Two open counts on one warehouse would be two truths waiting to be signed
    // off, and the second one would apply a difference the first already did.
    let open: Option<(Uuid,)> = sqlx::query_as(
        "select id from inventory_counts \
         where tenant_id = $1 and warehouse_id = $2 and closed_at is null",
    )
    .bind(user.tenant_id)
    .bind(body.warehouse_id)
    .fetch_optional(&mut *tx)
    .await?;
    if open.is_some() {
        return Err(ApiError::Conflict(
            "this warehouse already has a count that is not closed yet".to_string(),
        ));
    }

    let (id,): (Uuid,) = sqlx::query_as(
        "insert into inventory_counts (tenant_id, warehouse_id, count_date, note, created_by) \
         values ($1, $2, coalesce($3, current_date), $4, $5) returning id",
    )
    .bind(user.tenant_id)
    .bind(body.warehouse_id)
    .bind(body.date)
    .bind(body.note.as_deref())
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "insert into inventory_count_lines (count_id, product_id, expected) \
         select $1, sl.product_id, sl.quantity from stock_levels sl where sl.warehouse_id = $2",
    )
    .bind(id)
    .bind(body.warehouse_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let count = load_count(&state, user.tenant_id, id).await?;
    let items = lines_of(&state, id).await?;
    Ok(Json(CountDetail { count, items }))
}

/// Save what was counted. This is a draft: no stock moves until the count is
/// closed, so a half-finished or mistyped count cannot change the shelf.
async fn save_lines(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<SaveLinesRequest>,
) -> ApiResult<Json<CountDetail>> {
    for line in &body.lines {
        if let Some(counted) = line.counted {
            if counted < Decimal::ZERO {
                return Err(ApiError::BadRequest(
                    "a counted quantity cannot be negative".to_string(),
                ));
            }
        }
    }

    let mut tx = state.pg.begin().await?;

    let closed: Option<(Option<DateTime<Utc>>,)> = sqlx::query_as(
        "select closed_at from inventory_counts where id = $1 and tenant_id = $2 for update",
    )
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;

    match closed {
        None => return Err(ApiError::NotFound("count not found".to_string())),
        Some((Some(_),)) => {
            return Err(ApiError::Conflict(
                "a closed count cannot be changed".to_string(),
            ))
        }
        Some((None,)) => {}
    }

    for line in &body.lines {
        let updated = sqlx::query(
            "update inventory_count_lines set counted = $3 where id = $1 and count_id = $2",
        )
        .bind(line.line_id)
        .bind(id)
        .bind(line.counted)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(ApiError::NotFound(format!(
                "line {} is not on this count",
                line.line_id
            )));
        }
    }

    tx.commit().await?;

    let count = load_count(&state, user.tenant_id, id).await?;
    let items = lines_of(&state, id).await?;
    Ok(Json(CountDetail { count, items }))
}

/// Sign the count off. This is the only moment stock changes: every line whose
/// counted number differs from the books becomes a movement for the difference,
/// and the count is marked closed so it can never be applied twice.
async fn close_count(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<CountDetail>> {
    let mut tx = state.pg.begin().await?;

    let row: Option<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "select warehouse_id, closed_at from inventory_counts \
         where id = $1 and tenant_id = $2 for update",
    )
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;

    let (warehouse_id, closed_at) = match row {
        Some(found) => found,
        None => return Err(ApiError::NotFound("count not found".to_string())),
    };
    if closed_at.is_some() {
        return Err(ApiError::Conflict("this count is already closed".to_string()));
    }

    let lines: Vec<(Uuid, Uuid, Decimal, Option<Decimal>)> = sqlx::query_as(
        "select id, product_id, expected, counted from inventory_count_lines \
         where count_id = $1 for update",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;

    if lines.iter().any(|(_, _, _, counted)| counted.is_none()) {
        return Err(ApiError::BadRequest(
            "count every line before closing the count".to_string(),
        ));
    }

    let note = format!("جرد {}", Utc::now().date_naive());

    for (line_id, product_id, expected, counted) in &lines {
        let counted = counted.unwrap_or_default();

        // Stock moves while a count is open: a sale at ten o'clock changes the
        // shelf after the expected numbers were frozen. The adjustment has to be
        // counted against what is on the shelf now, or a sale would be counted
        // twice - once by itself and once by the count.
        let live: Option<(Decimal,)> = sqlx::query_as(
            "select quantity from stock_levels \
             where warehouse_id = $1 and product_id = $2 for update",
        )
        .bind(warehouse_id)
        .bind(product_id)
        .fetch_optional(&mut *tx)
        .await?;
        let live = live.map(|(quantity,)| quantity).unwrap_or_default();

        let adjustment = counted - live;

        sqlx::query(
            "update inventory_count_lines \
             set live_at_close = $2, adjustment = $3 where id = $1",
        )
        .bind(line_id)
        .bind(live)
        .bind(adjustment)
        .execute(&mut *tx)
        .await?;

        if adjustment == Decimal::ZERO {
            continue;
        }

        sqlx::query(
            "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
             on conflict (warehouse_id, product_id) \
             do update set quantity = $3, updated_at = now()",
        )
        .bind(warehouse_id)
        .bind(product_id)
        .bind(counted)
        .execute(&mut *tx)
        .await?;

        let note = if *expected == live {
            note.clone()
        } else {
            format!("{note} (الرصيد تحرك أثناء الجرد: كان {} وقت الفتح، {} وقت الإغلاق)", expected, live)
        };

        sqlx::query(
            "insert into stock_movements \
                (tenant_id, warehouse_id, product_id, delta, reason, note, created_by) \
             values ($1, $2, $3, $4, 'count_adjust', $5, $6)",
        )
        .bind(user.tenant_id)
        .bind(warehouse_id)
        .bind(product_id)
        .bind(adjustment)
        .bind(&note)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("update inventory_counts set closed_at = now() where id = $1 and tenant_id = $2")
        .bind(id)
        .bind(user.tenant_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    let count = load_count(&state, user.tenant_id, id).await?;
    let items = lines_of(&state, id).await?;
    Ok(Json(CountDetail { count, items }))
}

async fn load_count(state: &V1State, tenant_id: Uuid, id: Uuid) -> ApiResult<Count> {
    sqlx::query_as::<_, Count>(&format!(
        "select {COUNT_COLUMNS} from inventory_counts c \
         join warehouses w on w.id = c.warehouse_id \
         left join inventory_count_lines l on l.count_id = c.id \
         where c.id = $1 and c.tenant_id = $2 \
         {COUNT_GROUP}"
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("count not found".to_string()))
}

async fn lines_of(state: &V1State, id: Uuid) -> ApiResult<Vec<CountLine>> {
    let rows = sqlx::query_as::<_, CountLine>(
        "select l.id, l.product_id, p.sku, p.name, l.expected, l.counted, \
                case when l.counted is null then null else l.counted - l.expected end as difference, \
                l.live_at_close, l.adjustment \
         from inventory_count_lines l \
         join products p on p.id = l.product_id \
         where l.count_id = $1 \
         order by p.name",
    )
    .bind(id)
    .fetch_all(&state.pg)
    .await?;

    Ok(rows)
}
