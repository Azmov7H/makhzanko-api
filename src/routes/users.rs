use axum::{
    extract::{Extension, Path, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::{User, UserSafe};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", get(get_user).put(update_user).delete(delete_user))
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

async fn list_users(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<UserSafe>>> {
    if ctx.role != "OWNER" && ctx.role != "ADMIN" {
        return Err(ApiError::Forbidden);
    }

    let users_col = state.db.db.collection::<User>("User");
    let mut cursor = users_col
        .find(doc! { "tenantId": &ctx.tenant_id, "deletedAt": null })
        .await
        .map_err(ApiError::Database)?;

    let mut users = Vec::new();
    while let Ok(Some(user)) = cursor.try_next().await {
        users.push(user);
    }

    users.sort_by(|a, b| b.created_at.cmp(&a.created_at));

    let safe_users: Vec<UserSafe> = users.into_iter().map(|u| u.into()).collect();
    Ok(Json(safe_users))
}

async fn get_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<UserSafe>> {
    let users_col = state.db.db.collection::<User>("User");
    let user = users_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("User not found".to_string()))?;

    Ok(Json(user.into()))
}

async fn create_user(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateUserRequest>,
) -> ApiResult<Json<UserSafe>> {
    if ctx.role != "OWNER" {
        return Err(ApiError::Forbidden);
    }

    let password_hash = {
        use argon2::{Argon2, PasswordHasher};
        use password_hash::SaltString;
        use rand::rngs::OsRng;

        let salt = SaltString::generate(&mut OsRng);
        let argon2 = Argon2::default();
        argon2
            .hash_password(body.password.as_bytes(), &salt)
            .map_err(|e| ApiError::BadRequest(format!("Password hashing failed: {}", e)))?
            .to_string()
    };

    let id = crate::routes::auth_routes::generate_cuid_public();
    let role = body
        .role
        .as_deref()
        .and_then(crate::models::Role::from_stored_str)
        .unwrap_or(crate::models::Role::Staff);

    let user = User {
        id: id.clone(),
        email: body.email.clone(),
        password_hash: Some(password_hash),
        name: body.name.clone(),
        role,
        is_active: true,
        deleted_at: None,
        tenant_id: ctx.tenant_id.clone(),
        created_at: chrono::Utc::now().naive_utc(),
        updated_at: chrono::Utc::now().naive_utc(),
        can_deferred: body.can_deferred.unwrap_or(false),
    };

    let users_col = state.db.db.collection::<User>("User");
    users_col.insert_one(&user).await.map_err(ApiError::Database)?;

    Ok(Json(user.into()))
}

async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<UpdateUserRequest>,
) -> ApiResult<Json<UserSafe>> {
    if ctx.role != "OWNER" && ctx.role != "ADMIN" {
        return Err(ApiError::Forbidden);
    }

    // Role changes are OWNER-only: an ADMIN manages the team but cannot
    // promote anyone (including themselves). The stored value is normalised
    // so only the four known roles can ever reach the database.
    let new_role = match body.role.as_deref() {
        Some(raw) => {
            if ctx.role != "OWNER" {
                return Err(ApiError::Forbidden);
            }
            Some(
                crate::models::Role::from_stored_str(raw)
                    .ok_or_else(|| ApiError::BadRequest(format!("Unknown role: {}", raw)))?,
            )
        }
        None => None,
    };

    let users_col = state.db.db.collection::<User>("User");
    
    let mut update_doc = mongodb::bson::Document::new();
    if let Some(name) = body.name {
        update_doc.insert("name", name);
    }
    if let Some(role) = new_role {
        update_doc.insert("role", role.to_string());
    }
    if let Some(is_active) = body.is_active {
        update_doc.insert("isActive", is_active);
    }
    if let Some(can_deferred) = body.can_deferred {
        update_doc.insert("canDeferred", can_deferred);
    }
    
    let now_str = chrono::Utc::now().naive_utc().to_string(); // we use string to match serde mappings for NaiveDateTime
    update_doc.insert("updatedAt", now_str);

    let user = users_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": update_doc }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("User not found".to_string()))?;

    Ok(Json(user.into()))
}

async fn delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<serde_json::Value>> {
    if ctx.role != "OWNER" {
        return Err(ApiError::Forbidden);
    }

    let users_col = state.db.db.collection::<User>("User");
    
    let now_str = chrono::Utc::now().naive_utc().to_string();
    let result = users_col.update_one(
        doc! { "_id": &id, "tenantId": &ctx.tenant_id, "deletedAt": null },
        doc! { "$set": { "deletedAt": now_str.clone(), "updatedAt": now_str, "isActive": false } }
    )
    .await
    .map_err(ApiError::Database)?;

    if result.matched_count == 0 {
        return Err(ApiError::NotFound("User not found".to_string()));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}
