//! Stock movements: every in or out is a recorded row.
//!
//! The stock level and its movement are written in one transaction, so the
//! balance can never drift from the ledger. An out that would take a level
//! below zero is refused rather than stored.

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new().route(
        "/api/v1/stock/movements",
        get(list_movements).post(create_movement),
    )
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Movement {
    pub id: Uuid,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub delta: Decimal,
    pub reason: String,
    pub note: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub struct CreatedMovement {
    pub movement: Movement,
    pub quantity: Decimal,
}

#[derive(Deserialize)]
pub struct CreateMovementRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub delta: Decimal,
    pub reason: String,
    pub note: Option<String>,
}

#[derive(Deserialize)]
pub struct ListMovementsQuery {
    #[serde(rename = "productId")]
    pub product_id: Option<Uuid>,
}

async fn list_movements(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListMovementsQuery>,
) -> ApiResult<Json<Vec<Movement>>> {
    let rows = sqlx::query_as::<_, Movement>(
        "select id, warehouse_id, product_id, delta, reason, note, created_at \
         from stock_movements \
         where tenant_id = $1 and ($2::uuid is null or product_id = $2) \
         order by created_at desc \
         limit 100",
    )
    .bind(user.tenant_id)
    .bind(query.product_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn create_movement(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateMovementRequest>,
) -> ApiResult<Json<CreatedMovement>> {
    if body.delta.is_zero() {
        return Err(ApiError::BadRequest(
            "a movement needs a non-zero delta".to_string(),
        ));
    }
    let reason = body.reason.trim();
    if reason.is_empty() {
        return Err(ApiError::BadRequest("reason is required".to_string()));
    }

    let mut tx = state.pg.begin().await?;

    // Both rows must belong to this tenant, which also proves they exist.
    let owned: Option<(Uuid,)> = sqlx::query_as(
        "select w.id from warehouses w \
         join products p on p.tenant_id = w.tenant_id \
         where w.id = $1 and p.id = $2 and w.tenant_id = $3",
    )
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .bind(user.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    if owned.is_none() {
        return Err(ApiError::NotFound(
            "warehouse or product not found".to_string(),
        ));
    }

    // Lock the level row, if there is one, so two movements cannot both read
    // the same balance and one of them overwrite the other.
    let current: Option<(Decimal,)> = sqlx::query_as(
        "select quantity from stock_levels where warehouse_id = $1 and product_id = $2 for update",
    )
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current = current.map(|(quantity,)| quantity).unwrap_or_default();
    let next = current + body.delta;
    if next < Decimal::ZERO {
        return Err(ApiError::BadRequest(format!(
            "only {current} in stock, cannot move {}",
            body.delta
        )));
    }

    let (quantity,): (Decimal,) = sqlx::query_as(
        "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
         on conflict (warehouse_id, product_id) \
         do update set quantity = $3, updated_at = now() \
         returning quantity",
    )
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .bind(next)
    .fetch_one(&mut *tx)
    .await?;

    let movement = sqlx::query_as::<_, Movement>(
        "insert into stock_movements \
            (tenant_id, warehouse_id, product_id, delta, reason, note, created_by) \
         values ($1, $2, $3, $4, $5, $6, $7) \
         returning id, warehouse_id, product_id, delta, reason, note, created_at",
    )
    .bind(user.tenant_id)
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .bind(body.delta)
    .bind(reason)
    .bind(body.note.as_deref())
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(CreatedMovement { movement, quantity }))
}
