use axum::{
    extract::{Extension, State},
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::cookie::{Cookie, SameSite};
use axum_extra::extract::CookieJar;
use mongodb::bson::doc;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::auth::{self};
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::{DEFAULT_ACCOUNTS, UserSafe};

// ─── Request / Response DTOs ─────────────────────────────

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
    #[serde(rename = "companyName")]
    pub company_name: String,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub success: bool,
    pub user: Option<UserSafe>,
    pub token: Option<String>,
}

// ─── Routes ──────────────────────────────────────────────

/// Public auth routes (no JWT required)
pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/api/auth/register", post(register))
        .route("/api/auth/login", post(login))
}

/// Protected auth routes (JWT required)
pub fn protected_routes() -> Router<AppState> {
    Router::new()
        .route("/api/auth/me", get(me))
        .route("/api/auth/logout", post(logout))
}

// ─── Handlers ────────────────────────────────────────────

async fn register(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(body): Json<RegisterRequest>,
) -> ApiResult<(CookieJar, Json<AuthResponse>)> {
    let users_col = state.db.db.collection::<crate::models::User>("User");
    let tenants_col = state.db.db.collection::<crate::models::Tenant>("Tenant");
    let accounts_col = state.db.db.collection::<crate::models::Account>("Account");

    // 1. Check if user already exists
    let existing = users_col
        .find_one(doc! { "email": &body.email })
        .await
        .map_err(ApiError::Database)?;

    if existing.is_some() {
        return Err(ApiError::Conflict("User already exists".to_string()));
    }

    // 2. Hash password with argon2
    let password_hash = hash_password(&body.password)?;

    // 3. Generate slug
    let slug = format!(
        "{}-{}",
        body.company_name
            .to_lowercase()
            .replace(|c: char| c.is_whitespace(), "-"),
        chrono::Utc::now().timestamp_millis()
    );

    let tenant_id = generate_cuid_public();
    let user_id = generate_cuid_public();

    // Create tenant
    let new_tenant = crate::models::Tenant {
        id: tenant_id.clone(),
        name: body.company_name.clone(),
        slug,
        created_at: chrono::Utc::now().naive_utc(),
        updated_at: chrono::Utc::now().naive_utc(),
        currency: "SAR".to_string(),
        ai_dialect: crate::models::AiDialect::Fusha,
    };
    
    tenants_col.insert_one(new_tenant).await.map_err(ApiError::Database)?;

    // Create user
    let new_user = crate::models::User {
        id: user_id.clone(),
        email: body.email.clone(),
        password_hash: Some(password_hash),
        name: Some(body.name.clone()),
        role: crate::models::Role::Owner,
        is_active: true,
        deleted_at: None,
        tenant_id: tenant_id.clone(),
        created_at: chrono::Utc::now().naive_utc(),
        updated_at: chrono::Utc::now().naive_utc(),
        can_deferred: false,
    };

    users_col.insert_one(&new_user).await.map_err(ApiError::Database)?;

    // Create default chart of accounts
    let mut accounts = Vec::new();
    for account in DEFAULT_ACCOUNTS {
        let acc_id = generate_cuid_public();
        let acc_type = match account.account_type {
            "ASSET" => crate::models::AccountType::Asset,
            "LIABILITY" => crate::models::AccountType::Liability,
            "EQUITY" => crate::models::AccountType::Equity,
            "REVENUE" => crate::models::AccountType::Revenue,
            "EXPENSE" => crate::models::AccountType::Expense,
            _ => crate::models::AccountType::Asset,
        };
        accounts.push(crate::models::Account {
            id: acc_id,
            code: account.code.to_string(),
            name: account.name.to_string(),
            tenant_id: tenant_id.clone(),
            account_type: acc_type,
        });
    }
    
    if !accounts.is_empty() {
        accounts_col.insert_many(accounts).await.map_err(ApiError::Database)?;
    }

    // 5. Create JWT token
    let token = auth::create_token(
        &user_id,
        &body.email,
        "OWNER",
        &tenant_id,
        &state.config.jwt_secret,
    )
    .map_err(|e| ApiError::BadRequest(format!("Token creation failed: {}", e)))?;

    // 6. Set cookie
    let cookie = build_auth_cookie(&token, state.config.is_production());
    let jar = jar.add(cookie);

    let user_safe = UserSafe {
        id: user_id,
        email: body.email,
        name: Some(body.name),
        role: crate::models::Role::Owner,
        is_active: true,
        tenant_id,
        created_at: chrono::Utc::now().naive_utc(),
        can_deferred: false,
    };

    Ok((
        jar,
        Json(AuthResponse {
            success: true,
            user: Some(user_safe),
            token: Some(token),
        }),
    ))
}

async fn login(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(body): Json<LoginRequest>,
) -> ApiResult<(CookieJar, Json<AuthResponse>)> {
    let users_col = state.db.db.collection::<crate::models::User>("User");

    // 1. Find user by email
    let user = users_col
        .find_one(doc! { "email": &body.email })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::BadRequest("Invalid credentials".to_string()))?;

    // 2. Check user status
    if !user.is_active || user.deleted_at.is_some() {
        return Err(ApiError::BadRequest(
            "Invalid credentials or account disabled".to_string(),
        ));
    }

    // 3. Verify password
    let hash = user.password_hash.as_ref().ok_or_else(|| {
        ApiError::BadRequest("Account has no password set (invalid migration)".to_string())
    })?;
    verify_password(&body.password, hash)?;

    // 4. Create token
    let token = auth::create_token(
        &user.id,
        &user.email,
        &user.role.to_string(),
        &user.tenant_id,
        &state.config.jwt_secret,
    )
    .map_err(|e| ApiError::BadRequest(format!("Token creation failed: {}", e)))?;

    // 5. Set cookie
    let cookie = build_auth_cookie(&token, state.config.is_production());
    let jar = jar.add(cookie);

    let user_safe: UserSafe = user.into();

    Ok((
        jar,
        Json(AuthResponse {
            success: true,
            user: Some(user_safe),
            token: Some(token),
        }),
    ))
}

async fn me(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<UserSafe>> {
    let users_col = state.db.db.collection::<crate::models::User>("User");
    let user = users_col
        .find_one(doc! { "_id": &ctx.user_id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or(ApiError::Unauthorized)?;

    Ok(Json(user.into()))
}

async fn logout(jar: CookieJar) -> (CookieJar, Json<serde_json::Value>) {
    let cookie = Cookie::build(("saas_token", ""))
        .path("/")
        .max_age(time::Duration::ZERO)
        .http_only(true)
        .build();

    let jar = jar.remove(cookie);

    (jar, Json(serde_json::json!({ "success": true })))
}

// ─── Helpers ─────────────────────────────────────────────

fn hash_password(password: &str) -> ApiResult<String> {
    use argon2::{Argon2, PasswordHasher};
    use password_hash::SaltString;
    use rand::rngs::OsRng;

    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| ApiError::BadRequest(format!("Password hashing failed: {}", e)))?;

    Ok(hash.to_string())
}

fn verify_password(password: &str, hash: &str) -> ApiResult<()> {
    use argon2::{Argon2, PasswordVerifier};
    use password_hash::PasswordHash;

    // Try argon2 first
    if let Ok(parsed) = PasswordHash::new(hash) {
        let argon2 = Argon2::default();
        argon2
            .verify_password(password.as_bytes(), &parsed)
            .map_err(|_| ApiError::BadRequest("Invalid credentials".to_string()))?;
        return Ok(());
    }

    // Fallback: bcrypt verification for existing passwords hashed by Next.js
    // bcrypt hashes start with $2a$, $2b$, or $2y$
    if hash.starts_with("$2") {
        return Err(ApiError::BadRequest(
            "Please reset your password (legacy hash format)".to_string(),
        ));
    }

    Err(ApiError::BadRequest("Invalid credentials".to_string()))
}

fn build_auth_cookie(token: &str, is_production: bool) -> Cookie<'static> {
    let mut builder = Cookie::build(("saas_token", token.to_string()))
        .path("/")
        .max_age(time::Duration::days(1))
        .http_only(true)
        .same_site(SameSite::Lax);

    if is_production {
        builder = builder.secure(true);
    }

    builder.build()
}

/// Generate a CUID-like ID (simplified — uses UUID v4 for compatibility)
pub fn generate_cuid_public() -> String {
    use rand::Rng;
    let timestamp = chrono::Utc::now().timestamp_millis();
    let random: u64 = rand::thread_rng().gen();
    format!("c{}{}", base36_encode(timestamp as u64), base36_encode(random))
}

fn base36_encode(mut n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }
    let chars = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut result = Vec::new();
    while n > 0 {
        result.push(chars[(n % 36) as usize]);
        n /= 36;
    }
    result.reverse();
    String::from_utf8(result).unwrap()
}
