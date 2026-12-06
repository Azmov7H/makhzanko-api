//! Registration, login and "who am I" on PostgreSQL.

use axum::{extract::State, routing::{get, post}, Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use crate::auth::create_token;
use crate::errors::{ApiError, ApiResult};
use super::V1State;

const MIN_PASSWORD_LEN: usize = 10;

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/me", get(me))
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    /// Shop name, shown in the app.
    pub business_name: String,
    /// URL-safe tenant slug, unique across the platform.
    pub slug: String,
    pub email: String,
    pub password: String,
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct UserResponse {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: Uuid,
    #[serde(rename = "canDeferred")]
    pub can_deferred: bool,
}

#[derive(Serialize)]
pub struct AuthResponse {
    /// Send as `Authorization: Bearer <token>`. The web app stores it in an
    /// httpOnly cookie; native clients keep it in the platform keystore.
    pub token: String,
    pub user: UserResponse,
}

pub(super) fn hash_password(password: &str) -> Result<String, ApiError> {
    use argon2::{Argon2, PasswordHasher};
    use password_hash::SaltString;
    use rand::rngs::OsRng;

    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| ApiError::Internal(anyhow::anyhow!("password hashing failed: {error}")))
}

fn verify_password(password: &str, stored: &str) -> bool {
    use argon2::password_hash::PasswordHash;
    use argon2::{Argon2, PasswordVerifier};

    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

fn validate_password(password: &str) -> ApiResult<()> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(ApiError::BadRequest(format!(
            "Password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

fn validate_slug(slug: &str) -> ApiResult<()> {
    let ok = !slug.is_empty()
        && slug.len() <= 60
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        return Err(ApiError::BadRequest(
            "Slug may only contain lowercase letters, digits and hyphens".to_string(),
        ));
    }
    Ok(())
}

async fn register(
    State(state): State<V1State>,
    Json(body): Json<RegisterRequest>,
) -> ApiResult<Json<AuthResponse>> {
    let pool = &state.pg;

    validate_password(&body.password)?;
    validate_slug(body.slug.trim())?;
    if !body.email.contains('@') {
        return Err(ApiError::BadRequest("A valid email is required".to_string()));
    }
    if body.business_name.trim().is_empty() {
        return Err(ApiError::BadRequest("A business name is required".to_string()));
    }

    let password_hash = hash_password(&body.password)?;
    let mut tx = pool.begin().await?;

    let tenant_id: Uuid =
        sqlx::query_scalar("insert into tenants (name, slug) values ($1, $2) returning id")
            .bind(body.business_name.trim())
            .bind(body.slug.trim())
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| match &error {
                sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
                    ApiError::Conflict("That slug is already taken".to_string())
                }
                _ => ApiError::Sqlx(error),
            })?;

    let inserted = sqlx::query_as::<_, (Uuid, String, Option<String>, String)>(
        "insert into users (tenant_id, email, password_hash, name, role) \
         values ($1, $2::citext, $3, $4, 'OWNER') \
         returning id, email::text, name, role::text",
    )
    .bind(tenant_id)
    .bind(body.email.trim())
    .bind(&password_hash)
    .bind(body.name.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            ApiError::Conflict("That email is already registered".to_string())
        }
        _ => ApiError::Sqlx(error),
    })?;

    tx.commit().await?;

    let (user_id, email, name, role) = inserted;
    let token = create_token(
        &user_id.to_string(),
        &email,
        &role,
        &tenant_id.to_string(),
        &state.config.jwt_secret,
    )
    .map_err(|error| ApiError::Internal(anyhow::anyhow!("token creation failed: {error}")))?;

    Ok(Json(AuthResponse {
        token,
        user: UserResponse {
            id: user_id,
            email,
            name,
            role,
            tenant_id,
            can_deferred: false,
        },
    }))
}

async fn login(
    State(state): State<V1State>,
    Json(body): Json<LoginRequest>,
) -> ApiResult<Json<AuthResponse>> {
    let pool = &state.pg;

    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        tenant_id: Uuid,
        email: String,
        name: Option<String>,
        role: String,
        password_hash: String,
        is_active: bool,
        can_deferred: bool,
        deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    }

    let row = sqlx::query_as::<_, Row>(
        "select id, tenant_id, email::text as email, name, role::text as role, password_hash, \
                is_active, can_deferred, deleted_at \
         from users where email = $1::citext",
    )
    .bind(body.email.trim())
    .fetch_optional(pool)
    .await?;

    // Same answer whether the account is missing, disabled or the password is
    // wrong, so a caller learns nothing from the difference.
    let row = row.ok_or(ApiError::Unauthorized)?;
    if !row.is_active
        || row.deleted_at.is_some()
        || !verify_password(&body.password, &row.password_hash)
    {
        return Err(ApiError::Unauthorized);
    }

    let token = create_token(
        &row.id.to_string(),
        &row.email,
        &row.role,
        &row.tenant_id.to_string(),
        &state.config.jwt_secret,
    )
    .map_err(|error| ApiError::Internal(anyhow::anyhow!("token creation failed: {error}")))?;

    Ok(Json(AuthResponse {
        token,
        user: UserResponse {
            id: row.id,
            email: row.email,
            name: row.name,
            role: row.role,
            tenant_id: row.tenant_id,
            can_deferred: row.can_deferred,
        },
    }))
}

async fn me(user: AuthUser) -> Json<UserResponse> {
    Json(UserResponse {
        id: user.id,
        email: user.email,
        name: user.name,
        role: user.role.to_string(),
        tenant_id: user.tenant_id,
        can_deferred: user.can_deferred,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_short_passwords() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("long-enough-password").is_ok());
    }

    #[test]
    fn rejects_unsafe_slugs() {
        assert!(validate_slug("Cairo Shop").is_err());
        assert!(validate_slug("cairo-shop").is_ok());
        assert!(validate_slug("shop_1").is_err());
    }

    #[test]
    fn hashes_and_verifies_a_password() {
        let hash = hash_password("correct horse battery").expect("hash");
        assert!(verify_password("correct horse battery", &hash));
        assert!(!verify_password("wrong password", &hash));
        assert!(!verify_password("correct horse battery", "not-a-hash"));
    }
}
