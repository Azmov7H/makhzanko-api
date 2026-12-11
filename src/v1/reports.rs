//! Reports: what the shop earned, spent and owes over a period.
//!
//! Every figure comes from the same journal the accounting pages read, so a
//! report can never disagree with the ledger. Cancelled sales and purchases are
//! left out of the counts and the top products, but their reversals stay in the
//! journal, which is why the money figures still add up.

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{Datelike, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::extract::AuthUser;
use super::V1State;
use crate::errors::ApiResult;

pub fn routes() -> Router<V1State> {
    Router::new().route("/api/v1/reports/summary", get(summary))
}

#[derive(Deserialize)]
pub struct RangeQuery {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Serialize)]
pub struct TopProduct {
    pub name: String,
    pub sku: String,
    pub quantity: Decimal,
    pub revenue: Decimal,
}

#[derive(Serialize)]
pub struct DayPoint {
    pub date: NaiveDate,
    pub revenue: Decimal,
    pub expenses: Decimal,
}

#[derive(Serialize)]
pub struct Summary {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub revenue: Decimal,
    pub expenses: Decimal,
    pub purchases: Decimal,
    pub profit: Decimal,
    /// Sales made in the period, and how many of them were cancelled.
    pub sales: i64,
    pub voided: i64,
    /// Where the shop stands now, whatever period was asked for.
    pub cash: Decimal,
    pub receivables: Decimal,
    pub payables: Decimal,
    #[serde(rename = "topProducts")]
    pub top_products: Vec<TopProduct>,
    pub daily: Vec<DayPoint>,
}

async fn summary(
    State(state): State<V1State>,
    user: AuthUser,
    Query(range): Query<RangeQuery>,
) -> ApiResult<Json<Summary>> {
    let today = Utc::now().date_naive();
    let to = range.to.unwrap_or(today);
    let from = range
        .from
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(to.year(), to.month(), 1).unwrap_or(to));

    // Revenue and expenses over the period, from the journal itself.
    let kinds: Vec<(String, Decimal)> = sqlx::query_as(
        "select a.kind, coalesce(sum(l.credit - l.debit), 0) \
         from journal_lines l \
         join journal_entries e on e.id = l.entry_id \
         join accounts a on a.id = l.account_id \
         where e.tenant_id = $1 and e.entry_date between $2 and $3 \
         group by a.kind",
    )
    .bind(user.tenant_id)
    .bind(from)
    .bind(to)
    .fetch_all(&state.pg)
    .await?;

    let mut revenue = Decimal::ZERO;
    let mut expenses = Decimal::ZERO;
    for (kind, net) in kinds {
        match kind.as_str() {
            "revenue" => revenue += net,
            "expense" => expenses -= net,
            _ => {}
        }
    }

    let (purchases,): (Decimal,) = sqlx::query_as(
        "select coalesce(sum(total), 0) from purchases \
         where tenant_id = $1 and purchased_at between $2 and $3 and voided_at is null",
    )
    .bind(user.tenant_id)
    .bind(from)
    .bind(to)
    .fetch_one(&state.pg)
    .await?;

    let (sales, voided): (i64, i64) = sqlx::query_as(
        "select count(*) filter (where voided_at is null), \
                count(*) filter (where voided_at is not null) \
         from sales where tenant_id = $1 and created_at::date between $2 and $3",
    )
    .bind(user.tenant_id)
    .bind(from)
    .bind(to)
    .fetch_one(&state.pg)
    .await?;

    // Where the shop stands now, not just in the period.
    let balances: Vec<(String, Decimal)> = sqlx::query_as(
        "select a.code, coalesce(sum(l.debit - l.credit), 0) \
         from accounts a left join journal_lines l on l.account_id = a.id \
         where a.tenant_id = $1 and a.code = any($2) \
         group by a.code",
    )
    .bind(user.tenant_id)
    .bind(vec!["1100", "1200", "2100"])
    .fetch_all(&state.pg)
    .await?;

    let mut cash = Decimal::ZERO;
    let mut receivables = Decimal::ZERO;
    let mut payables = Decimal::ZERO;
    for (code, balance) in balances {
        match code.as_str() {
            "1100" => cash = balance,
            "1200" => receivables = balance,
            "2100" => payables = if balance.is_zero() { Decimal::ZERO } else { -balance },
            _ => {}
        }
    }

    let top_products: Vec<TopProduct> = sqlx::query_as::<_, (String, String, Decimal, Decimal)>(
        "select p.name, p.sku, sum(i.quantity), sum(i.line_total) \
         from sale_items i \
         join sales s on s.id = i.sale_id \
         join products p on p.id = i.product_id \
         where s.tenant_id = $1 and s.voided_at is null \
           and s.created_at::date between $2 and $3 \
         group by p.name, p.sku order by sum(i.line_total) desc limit 5",
    )
    .bind(user.tenant_id)
    .bind(from)
    .bind(to)
    .fetch_all(&state.pg)
    .await?
    .into_iter()
    .map(|(name, sku, quantity, revenue)| TopProduct {
        name,
        sku,
        quantity,
        revenue,
    })
    .collect();

    let daily: Vec<DayPoint> = sqlx::query_as::<_, (NaiveDate, Decimal, Decimal)>(
        "select e.entry_date, \
                coalesce(sum(case when a.kind = 'revenue' then l.credit - l.debit else 0 end), 0), \
                coalesce(sum(case when a.kind = 'expense' then l.debit - l.credit else 0 end), 0) \
         from journal_entries e \
         join journal_lines l on l.entry_id = e.id \
         join accounts a on a.id = l.account_id \
         where e.tenant_id = $1 and e.entry_date between $2 and $3 \
         group by e.entry_date order by e.entry_date",
    )
    .bind(user.tenant_id)
    .bind(from)
    .bind(to)
    .fetch_all(&state.pg)
    .await?
    .into_iter()
    .map(|(date, revenue, expenses)| DayPoint {
        date,
        revenue,
        expenses,
    })
    .collect();

    Ok(Json(Summary {
        from,
        to,
        revenue,
        expenses,
        purchases,
        profit: revenue - expenses,
        sales,
        voided,
        cash,
        receivables,
        payables,
        top_products,
        daily,
    }))
}
