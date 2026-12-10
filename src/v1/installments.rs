//! Installments: what a shop still has to collect from customers and to repay
//! to suppliers.
//!
//! Each row is one installment with exactly one party: a customer (a
//! collection, تحصيل) or a supplier (a repayment, سداد). Settling records that
//! the balance moved; it does not take or make a payment.

use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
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
        .route(
            "/api/v1/installments",
            get(list_installments).post(create_installment),
        )
        .route(
            "/api/v1/installments/{id}",
            get(get_installment).patch(update_installment),
        )
        .route("/api/v1/installments/{id}/settle", post(settle_installment))
        .route("/api/v1/installments/{id}/cancel", post(cancel_installment))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Installment {
    pub id: Uuid,
    pub amount: Decimal,
    #[serde(rename = "dueDate")]
    pub due_date: NaiveDate,
    pub status: String,
    #[serde(rename = "customerId")]
    pub customer_id: Option<Uuid>,
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<Uuid>,
    pub notes: Option<String>,
    #[serde(rename = "settledAt")]
    pub settled_at: Option<DateTime<Utc>>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    #[serde(rename = "updatedAt")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
pub struct ListInstallmentsQuery {
    /// collections, repayments, or left out for both.
    pub party: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateInstallmentRequest {
    pub amount: Decimal,
    #[serde(rename = "dueDate")]
    pub due_date: NaiveDate,
    #[serde(rename = "customerId")]
    pub customer_id: Option<Uuid>,
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<Uuid>,
    pub notes: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateInstallmentRequest {
    pub amount: Option<Decimal>,
    #[serde(rename = "dueDate")]
    pub due_date: Option<NaiveDate>,
    pub notes: Option<String>,
}

const COLUMNS: &str = "id, amount, due_date, status, customer_id, supplier_id, notes, \
     settled_at, created_at, updated_at";

async fn list_installments(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListInstallmentsQuery>,
) -> ApiResult<Json<Vec<Installment>>> {
    let requested = query.party.as_deref().map(str::trim).map(str::to_lowercase);
    let party = match requested.as_deref() {
        None | Some("") | Some("all") => None,
        Some("collections") => Some("collections".to_string()),
        Some("repayments") => Some("repayments".to_string()),
        Some(_) => {
            return Err(ApiError::BadRequest(
                "party must be collections or repayments".to_string(),
            ))
        }
    };

    let rows = sqlx::query_as::<_, Installment>(&format!(
        "select {COLUMNS} from installments \
         where tenant_id = $1 \
         and ($2::text is null \
              or ($2 = 'collections' and customer_id is not null) \
              or ($2 = 'repayments' and supplier_id is not null)) \
         order by (status = 'paid'), due_date asc \
         limit 200"
    ))
    .bind(user.tenant_id)
    .bind(party)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn get_installment(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Installment>> {
    let row = sqlx::query_as::<_, Installment>(&format!(
        "select {COLUMNS} from installments where id = $1 and tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("installment not found".to_string()))?;
    Ok(Json(row))
}

async fn create_installment(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateInstallmentRequest>,
) -> ApiResult<Json<Installment>> {
    if body.amount <= Decimal::ZERO {
        return Err(ApiError::BadRequest(
            "an installment amount must be above zero".to_string(),
        ));
    }
    if body.customer_id.is_some() == body.supplier_id.is_some() {
        return Err(ApiError::BadRequest(
            "an installment has either a customer or a supplier, not both".to_string(),
        ));
    }

    let notes = body
        .notes
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());

    let row = sqlx::query_as::<_, Installment>(&format!(
        "insert into installments (tenant_id, amount, due_date, customer_id, supplier_id, notes) \
         values ($1, $2, $3, $4, $5, $6) \
         returning {COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(body.amount)
    .bind(body.due_date)
    .bind(body.customer_id)
    .bind(body.supplier_id)
    .bind(notes)
    .fetch_one(&state.pg)
    .await?;
    Ok(Json(row))
}

async fn update_installment(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateInstallmentRequest>,
) -> ApiResult<Json<Installment>> {
    if let Some(amount) = body.amount {
        if amount <= Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "an installment amount must be above zero".to_string(),
            ));
        }
    }

    let notes = body.notes.map(|n| n.trim().to_string());

    let row = sqlx::query_as::<_, Installment>(&format!(
        "update installments set \
         amount = coalesce($3, amount), \
         due_date = coalesce($4, due_date), \
         notes = coalesce($5, notes), \
         updated_at = now() \
         where id = $1 and tenant_id = $2 \
         returning {COLUMNS}"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .bind(body.amount)
    .bind(body.due_date)
    .bind(notes)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("installment not found".to_string()))?;
    Ok(Json(row))
}

/// Records that the balance moved. It does not take or make a payment.
async fn settle_installment(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Installment>> {
    let row = sqlx::query_as::<_, Installment>(&format!(
        "update installments set status = 'paid', settled_at = now(), updated_at = now() \
         where id = $1 and tenant_id = $2 and status = 'unpaid' \
         returning {COLUMNS}"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?;

    match row {
        Some(row) => Ok(Json(row)),
        None => {
            let exists = sqlx::query_as::<_, (String,)>(
                "select status from installments where id = $1 and tenant_id = $2",
            )
            .bind(id)
            .bind(user.tenant_id)
            .fetch_optional(&state.pg)
            .await?;
            match exists {
                Some(_) => Err(ApiError::BadRequest(
                    "this installment is already settled".to_string(),
                )),
                None => Err(ApiError::NotFound("installment not found".to_string())),
            }
        }
    }
}

/// Call an installment off. The row stays with its own status, so the shop keeps
/// the record of what was expected and then cancelled.
async fn cancel_installment(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Installment>> {
    let row = sqlx::query_as::<_, Installment>(&format!(
        "update installments set status = 'cancelled', settled_at = null, updated_at = now() \
         where id = $1 and tenant_id = $2 and status <> 'cancelled' \
         returning {COLUMNS}"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?;

    match row {
        Some(row) => Ok(Json(row)),
        None => {
            let exists = sqlx::query_as::<_, (String,)>(
                "select status from installments where id = $1 and tenant_id = $2",
            )
            .bind(id)
            .bind(user.tenant_id)
            .fetch_optional(&state.pg)
            .await?;
            match exists {
                Some(_) => Err(ApiError::Conflict(
                    "this installment is already cancelled".to_string(),
                )),
                None => Err(ApiError::NotFound("installment not found".to_string())),
            }
        }
    }
}
