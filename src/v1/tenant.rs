//! The shop itself: its name and the currency it trades in.
//!
//! Every other v1 module is tenant-scoped from the token, so this is the one
//! place that reads the tenant row. Only the owner may change it.

use axum::{extract::State, routing::get, Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new().route("/api/v1/tenant", get(get_tenant).patch(update_tenant))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Tenant {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub currency: String,
}

#[derive(Deserialize)]
pub struct UpdateTenantRequest {
    pub name: Option<String>,
    pub currency: Option<String>,
}

/// Three ASCII letters, upper-cased. Anything else is refused rather than
/// stored, because invoices print this string as it is.
fn normalize_currency(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 3 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

async fn get_tenant(State(state): State<V1State>, user: AuthUser) -> ApiResult<Json<Tenant>> {
    let tenant = sqlx::query_as::<_, Tenant>(
        "select id, name, slug::text as slug, currency from tenants where id = $1",
    )
    .bind(user.tenant_id)
    .fetch_one(&state.pg)
    .await?;

    Ok(Json(tenant))
}

async fn update_tenant(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<UpdateTenantRequest>,
) -> ApiResult<Json<Tenant>> {
    if !user.is_owner() {
        return Err(ApiError::Forbidden);
    }

    let name = match body.name {
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(ApiError::BadRequest(
                    "The shop name cannot be empty".to_string(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };

    let currency = match body.currency {
        Some(raw) => Some(normalize_currency(&raw).ok_or_else(|| {
            ApiError::BadRequest("The currency must be a three letter code".to_string())
        })?),
        None => None,
    };

    if name.is_none() && currency.is_none() {
        return Err(ApiError::BadRequest("Nothing to change".to_string()));
    }

    let tenant = sqlx::query_as::<_, Tenant>(
        "update tenants set name = coalesce($2, name), currency = coalesce($3, currency) \
         where id = $1 \
         returning id, name, slug::text as slug, currency",
    )
    .bind(user.tenant_id)
    .bind(name)
    .bind(currency)
    .fetch_one(&state.pg)
    .await?;

    Ok(Json(tenant))
}

#[cfg(test)]
mod tests {
    use super::normalize_currency;

    #[test]
    fn currency_codes_are_normalised_or_refused() {
        assert_eq!(normalize_currency("egp").as_deref(), Some("EGP"));
        assert_eq!(normalize_currency("  usd ").as_deref(), Some("USD"));
        assert_eq!(normalize_currency("egyptian pound"), None);
        assert_eq!(normalize_currency("12"), None);
        assert_eq!(normalize_currency(""), None);
    }
}
