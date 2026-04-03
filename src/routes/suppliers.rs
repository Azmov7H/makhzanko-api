use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::Supplier;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/suppliers", get(list_suppliers).post(create_supplier))
        .route("/api/suppliers/{id}", get(get_supplier).put(update_supplier).delete(delete_supplier))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateSupplierRequest {
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    #[serde(rename = "creditLimit")]
    pub credit_limit: Option<f64>,
    pub notes: Option<String>,
}

async fn list_suppliers(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Supplier>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let filter = if let Some(search) = &query.search {
        let regex = mongodb::bson::Regex { pattern: search.clone(), options: "i".to_string() };
        doc! {
            "tenantId": &ctx.tenant_id,
            "$or": [
                { "name": { "$regex": regex.clone() } },
                { "phone": { "$regex": regex } }
            ]
        }
    } else {
        doc! { "tenantId": &ctx.tenant_id }
    };

    let suppliers_col = state.db.db.collection::<Supplier>("Supplier");
    let mut cursor = suppliers_col
        .find(filter)
        .sort(doc! { "name": 1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut suppliers = Vec::new();
    while let Ok(Some(s)) = cursor.try_next().await {
        suppliers.push(s);
    }

    Ok(Json(suppliers))
}

async fn get_supplier(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Supplier>> {
    let suppliers_col = state.db.db.collection::<Supplier>("Supplier");
    let supplier = suppliers_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Supplier not found".to_string()))?;

    Ok(Json(supplier))
}

async fn create_supplier(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateSupplierRequest>,
) -> ApiResult<Json<Supplier>> {
    let id = crate::routes::auth_routes::generate_cuid_public();

    let supplier = Supplier {
        id: id.clone(),
        name: body.name.clone(),
        phone: body.phone.clone(),
        email: body.email.clone(),
        address: body.address.clone(),
        credit_limit: rust_decimal::Decimal::from_f64_retain(body.credit_limit.unwrap_or(0.0)).unwrap_or_default(),
        notes: body.notes.clone(),
        tenant_id: ctx.tenant_id.clone(),
        created_at: chrono::Utc::now().naive_utc(),
        updated_at: chrono::Utc::now().naive_utc(),
    };

    let suppliers_col = state.db.db.collection::<Supplier>("Supplier");
    suppliers_col.insert_one(&supplier).await.map_err(ApiError::Database)?;

    Ok(Json(supplier))
}

async fn update_supplier(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateSupplierRequest>,
) -> ApiResult<Json<Supplier>> {
    let suppliers_col = state.db.db.collection::<Supplier>("Supplier");
    
    let now_str = chrono::Utc::now().naive_utc().to_string();
    let mut update_doc = doc! {
        "name": body.name,
        "creditLimit": rust_decimal::Decimal::from_f64_retain(body.credit_limit.unwrap_or(0.0)).unwrap_or_default().to_string(),
        "updatedAt": now_str
    };

    if let Some(p) = body.phone { update_doc.insert("phone", p); } else { update_doc.insert("phone", mongodb::bson::Bson::Null); }
    if let Some(e) = body.email { update_doc.insert("email", e); } else { update_doc.insert("email", mongodb::bson::Bson::Null); }
    if let Some(a) = body.address { update_doc.insert("address", a); } else { update_doc.insert("address", mongodb::bson::Bson::Null); }
    if let Some(n) = body.notes { update_doc.insert("notes", n); } else { update_doc.insert("notes", mongodb::bson::Bson::Null); }

    let supplier = suppliers_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": update_doc }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Supplier not found".to_string()))?;

    Ok(Json(supplier))
}

async fn delete_supplier(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<serde_json::Value>> {
    let suppliers_col = state.db.db.collection::<Supplier>("Supplier");
    let result = suppliers_col
        .delete_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?;

    if result.deleted_count == 0 {
        return Err(ApiError::NotFound("Supplier not found".to_string()));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}
