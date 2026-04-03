use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use rust_decimal::Decimal;
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::Expense;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/expenses", get(list_expenses).post(create_expense))
        .route("/api/expenses/{id}", delete_expense())
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateExpenseRequest {
    pub description: String,
    pub amount: f64,
    pub category: String,
}

async fn list_expenses(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Expense>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let expenses_col = state.db.db.collection::<Expense>("Expense");
    let mut cursor = expenses_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "date": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut expenses = Vec::new();
    while let Ok(Some(e)) = cursor.try_next().await {
        expenses.push(e);
    }

    Ok(Json(expenses))
}

async fn create_expense(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateExpenseRequest>,
) -> ApiResult<Json<Expense>> {
    let id = crate::routes::auth_routes::generate_cuid_public();

    let expense = Expense {
        id: id.clone(),
        description: body.description.clone(),
        amount: Decimal::from_f64_retain(body.amount).unwrap_or_default(),
        date: chrono::Utc::now().naive_utc(),
        category: body.category.clone(),
        tenant_id: ctx.tenant_id.clone(),
    };

    let expenses_col = state.db.db.collection::<Expense>("Expense");
    expenses_col.insert_one(&expense).await.map_err(ApiError::Database)?;

    Ok(Json(expense))
}

pub fn delete_expense() -> axum::routing::MethodRouter<AppState> {
    axum::routing::delete(
        |State(state): State<AppState>, Path(id): Path<String>, Extension(ctx): Extension<TenantContext>| async move {
            let expenses_col = state.db.db.collection::<Expense>("Expense");
            let result = expenses_col
                .delete_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
                .await
                .map_err(ApiError::Database)?;

            if result.deleted_count == 0 {
                return Err(ApiError::NotFound("Expense not found".to_string()));
            }

            Ok(Json(serde_json::json!({ "success": true })))
        },
    )
}
