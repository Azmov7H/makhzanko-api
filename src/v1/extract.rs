use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use axum_extra::extract::CookieJar;
use uuid::Uuid;

use crate::auth::verify_token;
use crate::errors::ApiError;
use crate::models::Role;
use super::V1State;

/// The authenticated user, loaded from PostgreSQL on every request.
///
/// The token carries identity; authority comes from this row, so a demoted or
/// deactivated account loses its powers immediately instead of at token expiry.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: Role,
    pub can_deferred: bool,
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: Uuid,
    tenant_id: Uuid,
    email: String,
    name: Option<String>,
    role: String,
    is_active: bool,
    can_deferred: bool,
    deleted_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl AuthUser {
    /// OWNER and ADMIN manage the team; role changes are OWNER-only.
    pub fn is_manager(&self) -> bool {
        matches!(self.role, Role::Owner | Role::Admin)
    }

    pub fn is_owner(&self) -> bool {
        matches!(self.role, Role::Owner)
    }
}

impl FromRequestParts<V1State> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &V1State,
    ) -> Result<Self, Self::Rejection> {
        let pool = &state.pg;

        // Bearer token first (desktop, mobile, scripts), then the cookie the web
        // app sets. A client with no cookie jar is fully supported.
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_string);

        let token = match bearer {
            Some(token) => token,
            None => {
                let jar = CookieJar::from_headers(&parts.headers);
                jar.get("saas_token")
                    .map(|cookie| cookie.value().to_string())
                    .ok_or(ApiError::Unauthorized)?
            }
        };

        let claims =
            verify_token(&token, &state.config.jwt_secret).map_err(|_| ApiError::Unauthorized)?;

        let user_id: Uuid = claims.user_id.parse().map_err(|_| ApiError::Unauthorized)?;

        let row = sqlx::query_as::<_, UserRow>(
            "select id, tenant_id, email::text as email, name, role::text as role, \
                    is_active, can_deferred, deleted_at \
             from users where id = $1",
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

        let row = row.ok_or(ApiError::Unauthorized)?;
        if !row.is_active || row.deleted_at.is_some() {
            return Err(ApiError::Unauthorized);
        }
        if row.tenant_id.to_string() != claims.tenant_id {
            return Err(ApiError::Unauthorized);
        }

        let role = Role::from_stored_str(&row.role).ok_or(ApiError::Unauthorized)?;

        Ok(AuthUser {
            id: row.id,
            tenant_id: row.tenant_id,
            email: row.email,
            name: row.name,
            role,
            can_deferred: row.can_deferred,
        })
    }
}
