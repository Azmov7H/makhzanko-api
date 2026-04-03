use axum::{
    extract::{Extension, Query, State},
    routing::get,
    Json, Router,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/reports/dashboard", get(get_dashboard_stats))
}

#[derive(Deserialize)]
pub struct DateRangeQuery {
    #[serde(rename = "startDate")]
    pub start_date: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(rename = "endDate")]
    pub end_date: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Serialize)]
pub struct DashboardStats {
    pub total_sales: Decimal,
    pub total_purchases: Decimal,
    pub total_expenses: Decimal,
    pub new_customers: i64,
}

async fn aggregate_sum(
    col: &mongodb::Collection<mongodb::bson::Document>,
    tenant_id: &str,
    start: &str,
    end: &str,
    field: &str,
    date_field: &str,
) -> core::result::Result<Decimal, ApiError> {
    let pipeline = vec![
        doc! { 
            "$match": { 
                "tenantId": tenant_id, 
                date_field: { "$gte": start, "$lte": end }
            } 
        },
        doc! {
            "$group": {
                "_id": mongodb::bson::Bson::Null,
                "total": { "$sum": { "$toDecimal": format!("${}", field) } }
            }
        }
    ];

    let mut cursor = col.aggregate(pipeline).await.map_err(ApiError::Database)?;
    use futures_util::TryStreamExt;
    if let Ok(Some(d)) = cursor.try_next().await {
        if let Ok(val) = d.get_decimal128("total") {
            let s = val.to_string();
            // Handle parsing potential BSON decimal representation smoothly
            if let Ok(dec) = rust_decimal::Decimal::from_str_exact(&s) {
                return Ok(dec);
            }
        }
    }
    Ok(Decimal::ZERO)
}

async fn get_dashboard_stats(
    State(state): State<AppState>,
    Query(query): Query<DateRangeQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<DashboardStats>> {
    
    let start_dt = query.start_date.unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).unwrap());
    let end_dt = query.end_date.unwrap_or_else(|| chrono::Utc::now() + chrono::Duration::days(365 * 100));

    let start = start_dt.naive_utc().to_string();
    let end = end_dt.naive_utc().to_string();

    let sales_col = state.db.db.collection::<mongodb::bson::Document>("Sale");
    let purchases_col = state.db.db.collection::<mongodb::bson::Document>("PurchaseOrder");
    let expenses_col = state.db.db.collection::<mongodb::bson::Document>("Expense");
    let customers_col = state.db.db.collection::<crate::models::Customer>("Customer");

    let total_sales = aggregate_sum(&sales_col, &ctx.tenant_id, &start, &end, "total", "date").await.unwrap_or_default();
    let total_purchases = aggregate_sum(&purchases_col, &ctx.tenant_id, &start, &end, "total", "date").await.unwrap_or_default();
    let total_expenses = aggregate_sum(&expenses_col, &ctx.tenant_id, &start, &end, "amount", "date").await.unwrap_or_default();

    let new_customers = customers_col.count_documents(
        doc! {
            "tenantId": &ctx.tenant_id,
            "createdAt": { "$gte": &start, "$lte": &end }
        }
    ).await.map_err(ApiError::Database).unwrap_or(0) as i64;

    Ok(Json(DashboardStats {
        total_sales,
        total_purchases,
        total_expenses,
        new_customers,
    }))
}
