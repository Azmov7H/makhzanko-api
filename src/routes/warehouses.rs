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
use crate::models::Warehouse;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/warehouses", get(list_warehouses).post(create_warehouse))
        .route("/api/warehouses/{id}", get(get_warehouse).put(update_warehouse).delete(delete_warehouse))
}

#[derive(Deserialize)]
pub struct CreateWarehouseRequest {
    pub name: String,
    pub location: Option<String>,
}

async fn list_warehouses(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Warehouse>>> {
    let warehouses_col = state.db.db.collection::<Warehouse>("Warehouse");
    let mut cursor = warehouses_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "name": 1 })
        .await
        .map_err(ApiError::Database)?;

    let mut warehouses = Vec::new();
    while let Ok(Some(w)) = cursor.try_next().await {
        warehouses.push(w);
    }

    Ok(Json(warehouses))
}

async fn get_warehouse(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Warehouse>> {
    let warehouses_col = state.db.db.collection::<Warehouse>("Warehouse");
    let warehouse = warehouses_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Warehouse not found".to_string()))?;

    Ok(Json(warehouse))
}

async fn create_warehouse(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateWarehouseRequest>,
) -> ApiResult<Json<Warehouse>> {
    let id = crate::routes::auth_routes::generate_cuid_public();

    let warehouse = Warehouse {
        id: id.clone(),
        name: body.name.clone(),
        location: body.location.clone(),
        tenant_id: ctx.tenant_id.clone(),
    };

    let warehouses_col = state.db.db.collection::<Warehouse>("Warehouse");
    warehouses_col.insert_one(&warehouse).await.map_err(ApiError::Database)?;

    Ok(Json(warehouse))
}

async fn update_warehouse(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateWarehouseRequest>,
) -> ApiResult<Json<Warehouse>> {
    let warehouses_col = state.db.db.collection::<Warehouse>("Warehouse");
    
    let mut update_doc = doc! { "name": &body.name };
    if let Some(l) = &body.location { update_doc.insert("location", l); }
    else { update_doc.insert("location", mongodb::bson::Bson::Null); }

    let warehouse = warehouses_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": update_doc }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Warehouse not found".to_string()))?;

    Ok(Json(warehouse))
}

async fn delete_warehouse(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<serde_json::Value>> {
    let warehouses_col = state.db.db.collection::<Warehouse>("Warehouse");
    let result = warehouses_col
        .delete_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?;

    if result.deleted_count == 0 {
        return Err(ApiError::NotFound("Warehouse not found".to_string()));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}
