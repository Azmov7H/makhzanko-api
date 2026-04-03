use axum::{
    extract::{Extension, Path, Query, State},
    routing::{get, put},
    Json, Router,
};
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::Notification;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/notifications", get(list_notifications))
        .route("/api/notifications/{id}/read", put(mark_read))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

async fn list_notifications(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Notification>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let notifs_col = state.db.db.collection::<Notification>("Notification");
    let mut cursor = notifs_col
        .find(doc! {
            "tenantId": &ctx.tenant_id,
            "$or": [
                { "userId": &ctx.user_id },
                { "userId": mongodb::bson::Bson::Null }
            ]
        })
        .sort(doc! { "createdAt": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut notifs = Vec::new();
    while let Ok(Some(n)) = cursor.try_next().await {
        notifs.push(n);
    }

    Ok(Json(notifs))
}

async fn mark_read(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Notification>> {
    let notifs_col = state.db.db.collection::<Notification>("Notification");

    let now_str = chrono::Utc::now().naive_utc().to_string();

    let notif = notifs_col
        .find_one_and_update(
            doc! {
                "_id": &id,
                "tenantId": &ctx.tenant_id,
                "$or": [
                    { "userId": &ctx.user_id },
                    { "userId": mongodb::bson::Bson::Null }
                ]
            },
            doc! { "$set": { "status": "READ", "updatedAt": &now_str } }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Notification not found or access denied".to_string()))?;

    Ok(Json(notif))
}
