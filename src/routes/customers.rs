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
use crate::models::Customer;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/customers", get(list_customers).post(create_customer))
        .route("/api/customers/{id}", get(get_customer).put(update_customer).delete(delete_customer))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateCustomerRequest {
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    #[serde(rename = "creditLimit")]
    pub credit_limit: Option<f64>,
    pub notes: Option<String>,
}

async fn list_customers(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Customer>>> {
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

    let customers_col = state.db.db.collection::<Customer>("Customer");
    let mut cursor = customers_col
        .find(filter)
        .sort(doc! { "name": 1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut customers = Vec::new();
    while let Ok(Some(c)) = cursor.try_next().await {
        customers.push(c);
    }

    Ok(Json(customers))
}

async fn get_customer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Customer>> {
    let customers_col = state.db.db.collection::<Customer>("Customer");
    let customer = customers_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Customer not found".to_string()))?;

    Ok(Json(customer))
}

async fn create_customer(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateCustomerRequest>,
) -> ApiResult<Json<Customer>> {
    let id = crate::routes::auth_routes::generate_cuid_public();

    let customer = Customer {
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

    let customers_col = state.db.db.collection::<Customer>("Customer");
    customers_col.insert_one(&customer).await.map_err(ApiError::Database)?;

    Ok(Json(customer))
}

async fn update_customer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateCustomerRequest>,
) -> ApiResult<Json<Customer>> {
    let customers_col = state.db.db.collection::<Customer>("Customer");
    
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

    let customer = customers_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": update_doc }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Customer not found".to_string()))?;

    Ok(Json(customer))
}

async fn delete_customer(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<serde_json::Value>> {
    let customers_col = state.db.db.collection::<Customer>("Customer");
    let result = customers_col
        .delete_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?;

    if result.deleted_count == 0 {
        return Err(ApiError::NotFound("Customer not found".to_string()));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}
