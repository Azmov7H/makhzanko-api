use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use axum_extra::extract::CookieJar;
use mongodb::bson::doc;
use serde::{Deserialize};

use crate::AppState;
use crate::errors::ApiError;

/// Tenant context extracted from JWT — injected into handlers via request extensions
#[derive(Debug, Clone)]
pub struct TenantContext {
    pub user_id: String,
    pub tenant_id: String,
    pub role: String,
    #[allow(dead_code)]
    pub email: String,
}

/// Auth middleware: extracts JWT from cookie or Authorization header,
/// verifies it, checks user is active in DB, and injects TenantContext.
pub async fn auth_middleware(
    State(state): State<AppState>,
    jar: CookieJar,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    // 1. Extract token from cookie "saas_token" or Authorization header
    let token = jar
        .get("saas_token")
        .map(|c| c.value().to_string())
        .or_else(|| {
            req.headers()
                .get("Authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .map(|s| s.to_string())
        });

    let token = token.ok_or(ApiError::Unauthorized)?;

    // 2. Verify JWT
    let claims = super::verify_token(&token, &state.config.jwt_secret)
        .map_err(|_| ApiError::Unauthorized)?;

    // 3. Verify user is still active in DB
    let users_col = state.db.db.collection::<UserCheck>("User");
    let user = users_col
        .find_one(doc! { "_id": &claims.user_id })
        .await
        .map_err(|_| ApiError::Unauthorized)?
        .ok_or(ApiError::Unauthorized)?;

    if !user.is_active || user.deleted_at.is_some() || user.tenant_id != claims.tenant_id {
        return Err(ApiError::Unauthorized);
    }

    // 4. Inject TenantContext into request extensions
    let context = TenantContext {
        user_id: claims.user_id,
        tenant_id: claims.tenant_id,
        role: claims.role,
        email: claims.email,
    };

    req.extensions_mut().insert(context);

    Ok(next.run(req).await)
}

/// Minimal struct just for the auth check query
#[derive(Debug, Deserialize)]
struct UserCheck {
    #[serde(rename = "isActive")]
    is_active: bool,
    #[serde(rename = "deletedAt")]
    deleted_at: Option<String>,
    #[serde(rename = "tenantId")]
    tenant_id: String,
}
