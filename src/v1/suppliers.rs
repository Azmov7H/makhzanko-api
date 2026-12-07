//! Suppliers: the people and companies a shop buys from.
//!
//! Same shape as customers and tenant-scoped from the token, so a supplier is
//! only ever visible inside the shop that created it.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/suppliers", get(list_suppliers).post(create_supplier))
        .route(
            "/api/v1/suppliers/{id}",
            get(get_supplier).patch(update_supplier),
        )
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Supplier {
    pub id: Uuid,
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub notes: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    #[serde(rename = "updatedAt")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize)]
pub struct ListSuppliersQuery {
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateSupplierRequest {
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub notes: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateSupplierRequest {
    pub name: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub notes: Option<String>,
}

const COLUMNS: &str = "id, name, phone, email, address, notes, created_at, updated_at";

async fn list_suppliers(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListSuppliersQuery>,
) -> ApiResult<Json<Vec<Supplier>>> {
    let search = query
        .q
        .map(|q| format!("%{}%", q.trim()))
        .filter(|q| q.len() > 2);

    let rows = sqlx::query_as::<_, Supplier>(&format!(
        "select {COLUMNS} from suppliers \
         where tenant_id = $1 \
           and ($2::text is null or name ilike $2 or phone ilike $2) \
         order by created_at desc \
         limit 100"
    ))
    .bind(user.tenant_id)
    .bind(search)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn get_supplier(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Supplier>> {
    let row = sqlx::query_as::<_, Supplier>(&format!(
        "select {COLUMNS} from suppliers where id = $1 and tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("supplier not found".to_string()))?;
    Ok(Json(row))
}

async fn create_supplier(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateSupplierRequest>,
) -> ApiResult<Json<Supplier>> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("name is required".to_string()));
    }

    let row = sqlx::query_as::<_, Supplier>(&format!(
        "insert into suppliers (tenant_id, name, phone, email, address, notes) \
         values ($1, $2, $3, $4, $5, $6) \
         returning {COLUMNS}"
    ))
    .bind(user.tenant_id)
    .bind(name)
    .bind(clean(body.phone))
    .bind(clean(body.email))
    .bind(clean(body.address))
    .bind(clean(body.notes))
    .fetch_one(&state.pg)
    .await?;

    Ok(Json(row))
}

async fn update_supplier(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateSupplierRequest>,
) -> ApiResult<Json<Supplier>> {
    // A field left out stays as it is; a field sent as an empty string is cleared.
    let name = body.name.map(|name| name.trim().to_string());
    if let Some(name) = &name {
        if name.is_empty() {
            return Err(ApiError::BadRequest("name cannot be empty".to_string()));
        }
    }

    let row = sqlx::query_as::<_, Supplier>(&format!(
        "update suppliers set \
            name = coalesce($3, name), \
            phone = case when $4 then $5 else phone end, \
            email = case when $6 then $7 else email end, \
            address = case when $8 then $9 else address end, \
            notes = case when $10 then $11 else notes end, \
            updated_at = now() \
         where id = $1 and tenant_id = $2 \
         returning {COLUMNS}"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .bind(name)
    .bind(body.phone.is_some())
    .bind(clean(body.phone))
    .bind(body.email.is_some())
    .bind(clean(body.email))
    .bind(body.address.is_some())
    .bind(clean(body.address))
    .bind(body.notes.is_some())
    .bind(clean(body.notes))
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("supplier not found".to_string()))?;

    Ok(Json(row))
}

/// An empty or blank optional text is stored as nothing, not as an empty string.
fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn blank_optional_fields_are_stored_as_nothing() {
        assert_eq!(clean(Some("  ".to_string())), None);
        assert_eq!(clean(Some(" 0100 000 ".to_string())).as_deref(), Some("0100 000"));
        assert_eq!(clean(None), None);
    }
}
