use axum::{
    extract::{Extension, Query, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::ActivityLog;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/activity-logs", get(list_activity_logs))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

async fn list_activity_logs(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<ActivityLog>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let logs_col = state.db.db.collection::<ActivityLog>("ActivityLog");
    let mut cursor = logs_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "createdAt": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut logs = Vec::new();
    while let Ok(Some(l)) = cursor.try_next().await {
        logs.push(l);
    }

    Ok(Json(logs))
}
