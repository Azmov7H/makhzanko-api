//! Warehouses, products and stock levels.
//!
//! Everything is tenant-scoped: the tenant comes from the authenticated user,
//! never from the request body, so one shop can never read or write another
//! shop's stock. A stock level is keyed by (warehouse, product) and is written
//! through one upsert, which keeps concurrent adjustments from creating
//! duplicate rows.

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route(
            "/api/v1/warehouses",
            get(list_warehouses).post(create_warehouse),
        )
        .route(
            "/api/v1/warehouses/{id}",
            get(get_warehouse).patch(update_warehouse),
        )
        .route("/api/v1/products", get(list_products).post(create_product))
        .route(
            "/api/v1/products/{id}",
            get(get_product).patch(update_product),
        )
        .route("/api/v1/stock", get(list_stock))
        .route("/api/v1/stock/adjust", post(adjust_stock))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Warehouse {
    pub id: Uuid,
    pub name: String,
    pub code: String,
    /// How many products actually sit in this warehouse, meaning a stock level
    /// above zero. It is a count of what is on the shelf, not of what has ever
    /// passed through it.
    pub products: i64,
}

#[derive(Deserialize)]
pub struct CreateWarehouseRequest {
    pub name: String,
    pub code: String,
}

#[derive(Deserialize)]
pub struct UpdateWarehouseRequest {
    pub name: Option<String>,
    pub code: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateProductRequest {
    pub sku: Option<String>,
    pub name: Option<String>,
    pub unit: Option<String>,
    pub price: Option<Decimal>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Product {
    pub id: Uuid,
    pub sku: String,
    pub name: String,
    pub unit: String,
    pub price: Decimal,
}

#[derive(Deserialize)]
pub struct CreateProductRequest {
    pub sku: String,
    pub name: String,
    pub unit: Option<String>,
    pub price: Option<Decimal>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct StockLevel {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
}

#[derive(Deserialize)]
pub struct AdjustStockRequest {
    #[serde(rename = "warehouseId")]
    pub warehouse_id: Uuid,
    #[serde(rename = "productId")]
    pub product_id: Uuid,
    pub quantity: Decimal,
}

async fn list_warehouses(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<Warehouse>>> {
    let rows = sqlx::query_as::<_, Warehouse>(
        "select w.id, w.name, w.code, \
                (select count(*) from stock_levels sl \
                  where sl.warehouse_id = w.id and sl.quantity > 0) as products \
         from warehouses w where w.tenant_id = $1 order by w.created_at",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn create_warehouse(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateWarehouseRequest>,
) -> ApiResult<Json<Warehouse>> {
    let name = body.name.trim();
    let code = body.code.trim();
    if name.is_empty() || code.is_empty() {
        return Err(ApiError::BadRequest("name and code are required".to_string()));
    }

    let row = sqlx::query_as::<_, Warehouse>(
        "insert into warehouses (tenant_id, name, code) values ($1, $2, $3) \
         returning id, name, code, 0::bigint as products",
    )
    .bind(user.tenant_id)
    .bind(name)
    .bind(code)
    .fetch_one(&state.pg)
    .await
    .map_err(duplicate_code)?;

    Ok(Json(row))
}

async fn get_warehouse(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Warehouse>> {
    let warehouse = sqlx::query_as::<_, Warehouse>(
        "select w.id, w.name, w.code, \
                (select count(*) from stock_levels sl \
                  where sl.warehouse_id = w.id and sl.quantity > 0) as products \
         from warehouses w where w.id = $1 and w.tenant_id = $2",
    )
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("warehouse not found".to_string()))?;

    Ok(Json(warehouse))
}

/// A warehouse is renamed in place. Its stock, its movements and every sale that
/// left from it keep pointing at the same row, so nothing has to be moved.
async fn update_warehouse(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateWarehouseRequest>,
) -> ApiResult<Json<Warehouse>> {
    if let Some(name) = body.name.as_deref() {
        if name.trim().is_empty() {
            return Err(ApiError::BadRequest("A name cannot be empty".to_string()));
        }
    }
    if let Some(code) = body.code.as_deref() {
        if code.trim().is_empty() {
            return Err(ApiError::BadRequest("A code cannot be empty".to_string()));
        }
    }

    let warehouse = sqlx::query_as::<_, Warehouse>(
        "update warehouses set \
            name = coalesce($3, name), \
            code = coalesce($4, code) \
         where id = $1 and tenant_id = $2 \
         returning id, name, code, 0::bigint as products",
    )
    .bind(id)
    .bind(user.tenant_id)
    .bind(body.name.as_deref().map(str::trim))
    .bind(body.code.as_deref().map(str::trim))
    .fetch_optional(&state.pg)
    .await
    .map_err(duplicate_code)?
    .ok_or_else(|| ApiError::NotFound("warehouse not found".to_string()))?;

    Ok(Json(warehouse))
}

async fn list_products(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<Product>>> {
    let rows = sqlx::query_as::<_, Product>(
        "select id, sku, name, unit, price from products where tenant_id = $1 order by created_at",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn create_product(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateProductRequest>,
) -> ApiResult<Json<Product>> {
    let sku = body.sku.trim();
    let name = body.name.trim();
    if sku.is_empty() || name.is_empty() {
        return Err(ApiError::BadRequest("sku and name are required".to_string()));
    }
    let unit = body.unit.unwrap_or_else(|| "piece".to_string());
    let price = body.price.unwrap_or_default();
    if price < Decimal::ZERO {
        return Err(ApiError::BadRequest("price cannot be negative".to_string()));
    }

    let row = sqlx::query_as::<_, Product>(
        "insert into products (tenant_id, sku, name, unit, price) values ($1, $2, $3, $4, $5) \
         returning id, sku, name, unit, price",
    )
    .bind(user.tenant_id)
    .bind(sku)
    .bind(name)
    .bind(unit.trim())
    .bind(price)
    .fetch_one(&state.pg)
    .await
    .map_err(duplicate_sku)?;

    Ok(Json(row))
}

async fn list_stock(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<StockLevel>>> {
    let rows = sqlx::query_as::<_, StockLevel>(
        "select s.warehouse_id, s.product_id, s.quantity \
         from stock_levels s \
         join warehouses w on w.id = s.warehouse_id \
         where w.tenant_id = $1 \
         order by s.updated_at desc",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn adjust_stock(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<AdjustStockRequest>,
) -> ApiResult<Json<StockLevel>> {
    if body.quantity < Decimal::ZERO {
        return Err(ApiError::BadRequest(
            "quantity cannot be negative".to_string(),
        ));
    }

    // Both rows must belong to this tenant, which also proves the product and
    // the warehouse exist. Anything else is indistinguishable from missing.
    let owned: Option<(Uuid,)> = sqlx::query_as(
        "select w.id from warehouses w \
         join products p on p.tenant_id = w.tenant_id \
         where w.id = $1 and p.id = $2 and w.tenant_id = $3",
    )
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?;
    if owned.is_none() {
        return Err(ApiError::NotFound(
            "warehouse or product not found".to_string(),
        ));
    }

    let row = sqlx::query_as::<_, StockLevel>(
        "insert into stock_levels (warehouse_id, product_id, quantity) values ($1, $2, $3) \
         on conflict (warehouse_id, product_id) \
         do update set quantity = excluded.quantity, updated_at = now() \
         returning warehouse_id, product_id, quantity",
    )
    .bind(body.warehouse_id)
    .bind(body.product_id)
    .bind(body.quantity)
    .fetch_one(&state.pg)
    .await?;

    Ok(Json(row))
}

fn duplicate_code(error: sqlx::Error) -> ApiError {
    match &error {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            ApiError::Conflict("a warehouse with that code already exists".to_string())
        }
        _ => ApiError::Sqlx(error),
    }
}

fn duplicate_sku(error: sqlx::Error) -> ApiError {
    match &error {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            ApiError::Conflict("a product with that SKU already exists".to_string())
        }
        _ => ApiError::Sqlx(error),
    }
}

/// One product, for the product page.
async fn get_product(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Product>> {
    let product = sqlx::query_as::<_, Product>(
        "select id, sku, name, unit, price from products where id = $1 and tenant_id = $2",
    )
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("product not found".to_string()))?;

    Ok(Json(product))
}

/// Edit a product. The sku stays unique inside the shop, so a clash is refused
/// with a message a shopkeeper can act on rather than a database error.
async fn update_product(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateProductRequest>,
) -> ApiResult<Json<Product>> {
    if let Some(sku) = body.sku.as_deref() {
        if sku.trim().is_empty() {
            return Err(ApiError::BadRequest("A sku cannot be empty".to_string()));
        }
    }
    if let Some(name) = body.name.as_deref() {
        if name.trim().is_empty() {
            return Err(ApiError::BadRequest("A name cannot be empty".to_string()));
        }
    }
    if let Some(price) = body.price {
        if price < Decimal::ZERO {
            return Err(ApiError::BadRequest("A price cannot be negative".to_string()));
        }
    }

    let product = sqlx::query_as::<_, Product>(
        "update products set \
            sku = coalesce($3, sku), \
            name = coalesce($4, name), \
            unit = coalesce($5, unit), \
            price = coalesce($6, price) \
         where id = $1 and tenant_id = $2 \
         returning id, sku, name, unit, price",
    )
    .bind(id)
    .bind(user.tenant_id)
    .bind(body.sku.as_deref().map(str::trim))
    .bind(body.name.as_deref().map(str::trim))
    .bind(body.unit.as_deref().map(str::trim))
    .bind(body.price)
    .fetch_optional(&state.pg)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            ApiError::Conflict("Another product already uses that sku".to_string())
        }
        _ => ApiError::Sqlx(error),
    })?
    .ok_or_else(|| ApiError::NotFound("product not found".to_string()))?;

    Ok(Json(product))
}
