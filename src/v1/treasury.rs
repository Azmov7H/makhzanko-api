//! Treasury: cash in hand, moved without a sale or a purchase.
//!
//! One table of movements per tenant. Money in raises the balance and money
//! out lowers it; the balance is summed from the rows on every read, so it can
//! never drift away from the movements a shop can see.

use axum::{
    extract::State,
    routing::{get, post},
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
        .route("/api/v1/treasury", get(get_treasury))
        .route("/api/v1/treasury/movements", post(create_movement))
        .route(
            "/api/v1/treasury/movements/{id}",
            axum::routing::delete(delete_movement),
        )
}

#[derive(Serialize, sqlx::FromRow)]
pub struct CashMovement {
    pub id: Uuid,
    pub direction: String,
    pub amount: Decimal,
    pub description: String,
    #[serde(rename = "movedAt")]
    pub moved_at: NaiveDate,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct Treasury {
    /// Everything that came in minus everything that went out.
    pub balance: Decimal,
    pub movements: Vec<CashMovement>,
}

#[derive(Deserialize)]
pub struct CreateMovementRequest {
    /// "in" for money received, "out" for money paid.
    pub direction: String,
    pub amount: Decimal,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "movedAt")]
    pub moved_at: Option<NaiveDate>,
}

const COLUMNS: &str = "id, direction, amount, description, moved_at, created_at";

async fn get_treasury(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Treasury>> {
    let balance: Decimal = sqlx::query_scalar(
        "select coalesce(sum(case when direction = 'in' then amount else -amount end), 0) \
         from cash_movements where tenant_id = $1",
    )
    .bind(user.tenant_id)
    .fetch_one(&state.pg)
    .await?;

    let movements = sqlx::query_as::<_, CashMovement>(&format!(
        "select {COLUMNS} from cash_movements where tenant_id = $1 \
         order by moved_at desc, created_at desc limit 200"
    ))
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;

    Ok(Json(Treasury {
        balance,
        movements,
    }))
}

async fn create_movement(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateMovementRequest>,
) -> ApiResult<Json<CashMovement>> {
    if body.amount <= Decimal::ZERO {
        return Err(ApiError::BadRequest(
            "a treasury amount must be above zero".to_string(),
        ));
    }

    let direction = body.direction.trim().to_lowercase();
    if direction != "in" && direction != "out" {
        return Err(ApiError::BadRequest(
            "direction must be in or out".to_string(),
        ));
    }

    let mut tx = state.pg.begin().await?;

    let row = sqlx::query_as::<_, CashMovement>(&format!(
        "insert into cash_movements (tenant_id, direction, amount, description, moved_at, created_by) \
         values ($1, $2, $3, $4, coalesce($5, current_date), $6) \
         returning {COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(&direction)
    .bind(body.amount)
    .bind(body.description.trim())
    .bind(body.moved_at)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    // Money the owner put in (or took out): the drawer moves against capital.
    let memo = if row.description.is_empty() {
        "حركة خزينة".to_string()
    } else {
        row.description.clone()
    };
    let postings = if row.direction == "in" {
        vec![
            accounting::Posting::debit(accounting::CASH, row.amount, &memo),
            accounting::Posting::credit(accounting::CAPITAL, row.amount, &memo),
        ]
    } else {
        vec![
            accounting::Posting::debit(accounting::CAPITAL, row.amount, &memo),
            accounting::Posting::credit(accounting::CASH, row.amount, &memo),
        ]
    };
    accounting::post(
        &mut tx,
        user.tenant_id,
        row.moved_at,
        &memo,
        "treasury",
        Some(row.id),
        Some(user.id),
        &postings,
    )
    .await?;

    tx.commit().await?;
    Ok(Json(row))
}

/// Remove a movement and the entry it posted, so the books never keep a movement
/// the shop has taken back.
async fn delete_movement(
    State(state): State<V1State>,
    user: AuthUser,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    let mut tx = state.pg.begin().await?;

    let deleted = sqlx::query("delete from cash_movements where id = $1 and tenant_id = $2")
        .bind(id)
        .bind(user.tenant_id)
        .execute(&mut *tx)
        .await?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound("movement not found".to_string()));
    }

    accounting::remove_source(&mut tx, user.tenant_id, "treasury", id).await?;

    tx.commit().await?;
    Ok(Json(serde_json::json!({ "deleted": true })))
}
