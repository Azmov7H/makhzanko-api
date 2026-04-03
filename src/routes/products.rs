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
use crate::models::Product;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/products", get(list_products).post(create_product))
        .route("/api/products/{id}", get(get_product).put(update_product).delete(delete_product))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub search: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub struct CreateProductRequest {
    pub name: String,
    pub sku: String,
    pub description: Option<String>,
    pub price: f64,
    pub cost: f64,
    #[serde(rename = "minStock")]
    pub min_stock: Option<i32>,
}

#[derive(Deserialize)]
pub struct UpdateProductRequest {
    pub name: Option<String>,
    pub sku: Option<String>,
    pub description: Option<String>,
    pub price: Option<f64>,
    pub cost: Option<f64>,
    #[serde(rename = "minStock")]
    pub min_stock: Option<i32>,
}

async fn list_products(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Product>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let filter = if let Some(search) = &query.search {
        let regex = mongodb::bson::Regex { pattern: search.clone(), options: "i".to_string() };
        doc! {
            "tenantId": &ctx.tenant_id,
            "$or": [
                { "name": { "$regex": regex.clone() } },
                { "sku": { "$regex": regex } }
            ]
        }
    } else {
        doc! { "tenantId": &ctx.tenant_id }
    };

    let products_col = state.db.db.collection::<Product>("Product");
    let mut cursor = products_col
        .find(filter)
        .sort(doc! { "name": 1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut products = Vec::new();
    while let Ok(Some(p)) = cursor.try_next().await {
        products.push(p);
    }

    Ok(Json(products))
}

async fn get_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Product>> {
    let products_col = state.db.db.collection::<Product>("Product");
    let product = products_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Product not found".to_string()))?;

    Ok(Json(product))
}

async fn create_product(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateProductRequest>,
) -> ApiResult<Json<Product>> {
    let id = crate::routes::auth_routes::generate_cuid_public();

    let product = Product {
        id: id.clone(),
        name: body.name.clone(),
        sku: body.sku.clone(),
        description: body.description.clone(),
        price: rust_decimal::Decimal::from_f64_retain(body.price).unwrap_or_default(),
        cost: rust_decimal::Decimal::from_f64_retain(body.cost).unwrap_or_default(),
        min_stock: body.min_stock.unwrap_or(0),
        tenant_id: ctx.tenant_id.clone(),
    };

    let products_col = state.db.db.collection::<Product>("Product");
    products_col.insert_one(&product).await.map_err(ApiError::Database)?;

    Ok(Json(product))
}

async fn update_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<UpdateProductRequest>,
) -> ApiResult<Json<Product>> {
    let products_col = state.db.db.collection::<Product>("Product");

    let mut update_doc = doc! {};
    if let Some(n) = body.name { update_doc.insert("name", n); }
    if let Some(s) = body.sku { update_doc.insert("sku", s); }
    if let Some(d) = body.description { update_doc.insert("description", d); } else if body.description.is_some() { update_doc.insert("description", mongodb::bson::Bson::Null); }
    if let Some(p) = body.price { update_doc.insert("price", rust_decimal::Decimal::from_f64_retain(p).unwrap_or_default().to_string()); }
    if let Some(c) = body.cost { update_doc.insert("cost", rust_decimal::Decimal::from_f64_retain(c).unwrap_or_default().to_string()); }
    if let Some(m) = body.min_stock { update_doc.insert("minStock", m); }

    if update_doc.is_empty() {
        let product = products_col
            .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
            .await
            .map_err(ApiError::Database)?
            .ok_or_else(|| ApiError::NotFound("Product not found".to_string()))?;
        return Ok(Json(product));
    }

    let product = products_col
        .find_one_and_update(
            doc! { "_id": &id, "tenantId": &ctx.tenant_id },
            doc! { "$set": update_doc }
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Product not found".to_string()))?;

    Ok(Json(product))
}

async fn delete_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<serde_json::Value>> {
    let products_col = state.db.db.collection::<Product>("Product");
    let result = products_col
        .delete_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?;

    if result.deleted_count == 0 {
        return Err(ApiError::NotFound("Product not found".to_string()));
    }

    Ok(Json(serde_json::json!({ "success": true })))
}
