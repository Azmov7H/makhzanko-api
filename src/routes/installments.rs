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
use crate::models::Installment;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/installments", get(list_installments))
        .route("/api/installments/{id}/pay", put(pay_installment))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

async fn list_installments(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Installment>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let installments_col = state.db.db.collection::<Installment>("Installment");
    let mut cursor = installments_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "dueDate": 1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut installments = Vec::new();
    while let Ok(Some(i)) = cursor.try_next().await {
        installments.push(i);
    }

    Ok(Json(installments))
}

async fn pay_installment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Installment>> {
    let installments_col = state.db.db.collection::<Installment>("Installment");

    let existing = installments_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Installment not found".to_string()))?;

    if existing.status == "PAID" {
        return Err(ApiError::BadRequest("Installment is already paid".to_string()));
    }

    let now_str = chrono::Utc::now().naive_utc().to_string();
    
    let installment = installments_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": { "status": "PAID", "paidAt": &now_str, "updatedAt": &now_str } }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Installment not found".to_string()))?;

    Ok(Json(installment))
}
