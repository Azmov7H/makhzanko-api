//! Expenses: money the shop spent that is not stock.
//!
//! Same shape as customers and suppliers, tenant-scoped. The category set is the
//! one the old screen used, so a shop's habits carry over unchanged.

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
        .route("/api/v1/expenses", get(list_expenses).post(create_expense))
        .route(
            "/api/v1/expenses/{id}",
            get(get_expense).delete(delete_expense),
        )
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Expense {
    pub id: Uuid,
    pub amount: Decimal,
    pub category: String,
    pub description: String,
    #[serde(rename = "spentAt")]
    pub spent_at: NaiveDate,
    pub note: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
pub struct ListExpensesQuery {
    /// A month as YYYY-MM; left out means every expense.
    pub month: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateExpenseRequest {
    pub amount: Decimal,
    pub category: String,
    pub description: String,
    #[serde(rename = "spentAt")]
    pub spent_at: Option<NaiveDate>,
    pub note: Option<String>,
}

const COLUMNS: &str = "id, amount, category, description, spent_at, note, created_at";

const CATEGORIES: [&str; 7] = [
    "RENT",
    "UTILITIES",
    "SALARIES",
    "MARKETING",
    "MAINTENANCE",
    "SUPPLIES",
    "OTHER",
];

async fn list_expenses(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListExpensesQuery>,
) -> ApiResult<Json<Vec<Expense>>> {
    let month_start = match query.month.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(month) => {
            let parsed = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").map_err(|_| {
                ApiError::BadRequest("month must look like YYYY-MM".to_string())
            })?;
            Some(parsed)
        }
        None => None,
    };

    let rows = sqlx::query_as::<_, Expense>(&format!(
        "select {COLUMNS} from expenses \
         where tenant_id = $1 \
         and ($2::date is null or (spent_at >= $2 and spent_at < ($2::date + interval '1 month'))) \
         order by spent_at desc, created_at desc \
         limit 200"
    ))
    .bind(user.tenant_id)
    .bind(month_start)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn get_expense(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Expense>> {
    let row = sqlx::query_as::<_, Expense>(&format!(
        "select {COLUMNS} from expenses where id = $1 and tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("expense not found".to_string()))?;
    Ok(Json(row))
}

async fn create_expense(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateExpenseRequest>,
) -> ApiResult<Json<Expense>> {
    if body.amount <= Decimal::ZERO {
        return Err(ApiError::BadRequest(
            "an expense amount must be above zero".to_string(),
        ));
    }

    let category = body.category.trim().to_uppercase();
    if !CATEGORIES.contains(&category.as_str()) {
        return Err(ApiError::BadRequest(format!(
            "category must be one of {}",
            CATEGORIES.join(", ")
        )));
    }

    let description = body.description.trim();
    if description.is_empty() {
        return Err(ApiError::BadRequest(
            "a description is required".to_string(),
        ));
    }

    let note = body
        .note
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());

    let mut tx = state.pg.begin().await?;

    let row = sqlx::query_as::<_, Expense>(&format!(
        "insert into expenses \
            (tenant_id, amount, category, description, spent_at, note, created_by) \
         values ($1, $2, $3, $4, coalesce($5, current_date), $6, $7) \
         returning {COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(body.amount)
    .bind(&category)
    .bind(description)
    .bind(body.spent_at)
    .bind(note)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;

    // Money left the drawer as an expense. Same transaction as the expense.
    let memo = format!("مصروف: {}", row.description);
    accounting::post(
        &mut tx,
        user.tenant_id,
        row.spent_at,
        &memo,
        "expense",
        Some(row.id),
        Some(user.id),
        &[
            accounting::Posting::debit(accounting::EXPENSES, row.amount, &memo),
            accounting::Posting::credit(accounting::CASH, row.amount, &memo),
        ],
    )
    .await?;

    tx.commit().await?;
    Ok(Json(row))
}

async fn delete_expense(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    let mut tx = state.pg.begin().await?;

    let deleted = sqlx::query("delete from expenses where id = $1 and tenant_id = $2")
        .bind(id)
        .bind(user.tenant_id)
        .execute(&mut *tx)
        .await?;

    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound("expense not found".to_string()));
    }

    // The journal keeps no movement the shop has removed.
    accounting::remove_source(&mut tx, user.tenant_id, "expense", id).await?;

    tx.commit().await?;
    Ok(Json(serde_json::json!({ "deleted": true })))
}
