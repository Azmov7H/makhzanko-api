//! Team management on PostgreSQL.
//!
//! Rules carried over from the reviewed auth work: only an OWNER may change a
//! role, an ADMIN cannot promote anyone (including themselves), and only the
//! four known roles can ever reach the database.

use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::auth::UserResponse;
use super::extract::AuthUser;
use crate::errors::{ApiError, ApiResult};
use crate::models::Role;
use super::V1State;

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/users", get(list_users).post(create_user))
        .route("/api/v1/users/{id}", axum::routing::patch(update_user))
}

#[derive(Deserialize)]
pub struct CreateUserRequest {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
    pub role: Option<String>,
    #[serde(rename = "canDeferred")]
    pub can_deferred: Option<bool>,
}

#[derive(Deserialize)]
pub struct UpdateUserRequest {
    pub name: Option<String>,
    pub role: Option<String>,
    #[serde(rename = "isActive")]
    pub is_active: Option<bool>,
    #[serde(rename = "canDeferred")]
    pub can_deferred: Option<bool>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct TeamMember {
    pub id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: Uuid,
    #[serde(rename = "canDeferred")]
    pub can_deferred: bool,
    #[serde(rename = "isActive")]
    pub is_active: bool,
}

async fn list_users(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<TeamMember>>> {
    if !user.is_manager() {
        return Err(ApiError::Forbidden);
    }
    let pool = &state.pg;

    let members = sqlx::query_as::<_, TeamMember>(
        "select id, email::text as email, name, role::text as role, tenant_id, \
                can_deferred, is_active \
         from users \
         where tenant_id = $1 and deleted_at is null \
         order by created_at",
    )
    .bind(user.tenant_id)
    .fetch_all(pool)
    .await?;

    Ok(Json(members))
}

async fn create_user(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateUserRequest>,
) -> ApiResult<Json<UserResponse>> {
    if !user.is_owner() {
        return Err(ApiError::Forbidden);
    }
    let pool = &state.pg;

    let role = match body.role.as_deref() {
        Some(raw) => Role::from_stored_str(raw)
            .ok_or_else(|| ApiError::BadRequest(format!("Unknown role: {raw}")))?,
        None => Role::Staff,
    };
    if matches!(role, Role::Owner) {
        return Err(ApiError::Conflict(
            "A tenant already has its owner".to_string(),
        ));
    }
    if !body.email.contains('@') {
        return Err(ApiError::BadRequest("A valid email is required".to_string()));
    }

    let password_hash = super::auth::hash_password(&body.password)?;

    let inserted = sqlx::query_as::<_, (Uuid, String, Option<String>, String)>(
        "insert into users (tenant_id, email, password_hash, name, role, can_deferred) \
         values ($1, $2::citext, $3, $4, $5::user_role, $6) \
         returning id, email::text, name, role::text",
    )
    .bind(user.tenant_id)
    .bind(body.email.trim())
    .bind(&password_hash)
    .bind(body.name.as_deref())
    .bind(role.to_string())
    .bind(body.can_deferred.unwrap_or(false))
    .fetch_one(pool)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            ApiError::Conflict("That email is already registered".to_string())
        }
        _ => ApiError::Sqlx(error),
    })?;

    let (id, email, name, role) = inserted;
    Ok(Json(UserResponse {
        id,
        email,
        name,
        role,
        tenant_id: user.tenant_id,
        can_deferred: body.can_deferred.unwrap_or(false),
    }))
}

async fn update_user(
    State(state): State<V1State>,
    Path(id): Path<Uuid>,
    user: AuthUser,
    Json(body): Json<UpdateUserRequest>,
) -> ApiResult<Json<TeamMember>> {
    if !user.is_manager() {
        return Err(ApiError::Forbidden);
    }
    let pool = &state.pg;

    // A role change is OWNER-only and must be one of the four known roles.
    let new_role = match body.role.as_deref() {
        Some(raw) => {
            if !user.is_owner() {
                return Err(ApiError::Forbidden);
            }
            let parsed = Role::from_stored_str(raw)
                .ok_or_else(|| ApiError::BadRequest(format!("Unknown role: {raw}")))?;
            if matches!(parsed, Role::Owner) {
                return Err(ApiError::Conflict(
                    "Ownership cannot be transferred here".to_string(),
                ));
            }
            Some(parsed.to_string())
        }
        None => None,
    };

    let updated = sqlx::query_as::<_, TeamMember>(
        "update users set \
            name = coalesce($3, name), \
            role = coalesce($4::user_role, role), \
            is_active = coalesce($5, is_active), \
            can_deferred = coalesce($6, can_deferred), \
            updated_at = now() \
         where id = $1 and tenant_id = $2 and deleted_at is null \
         returning id, email::text as email, name, role::text as role, tenant_id, \
                   can_deferred, is_active",
    )
    .bind(id)
    .bind(user.tenant_id)
    .bind(body.name.as_deref())
    .bind(new_role)
    .bind(body.is_active)
    .bind(body.can_deferred)
    .fetch_optional(pool)
    .await?;

    let member = updated.ok_or_else(|| ApiError::NotFound("User not found".to_string()))?;
    Ok(Json(member))
}
