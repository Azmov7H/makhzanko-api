//! Accounting: the double-entry journal every money movement posts into.
//!
//! A shop should not have to trust a number it cannot take apart. Each sale, purchase,
//! expense and treasury movement writes one journal entry with its own debit and credit
//! lines, and the database refuses any entry whose two sides do not match. Balances are
//! summed from those lines on every read, so a balance can never drift away from the
//! entries behind it.
//!
//! Accounts start from a small chart (see `0013_accounting.sql`); the codes below are the
//! ones the shop's own actions post to.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use super::extract::AuthUser;
use super::V1State;
use crate::errors::{ApiError, ApiResult};

pub fn routes() -> Router<V1State> {
    Router::new()
        .route("/api/v1/accounts", get(list_accounts))
        .route(
            "/api/v1/journal",
            get(list_entries).post(create_entry),
        )
        .route("/api/v1/journal/{id}", get(get_entry))
        .route("/api/v1/accounts/{code}/ledger", get(get_ledger))
        .route("/api/v1/balance-sheet", get(get_balance_sheet))
}

/// Cash in the drawer.
pub const CASH: &str = "1100";
/// What customers still owe the shop.
pub const CUSTOMERS: &str = "1200";
/// Stock on the shelf, at cost.
pub const STOCK: &str = "1300";
/// What the shop still owes suppliers.
pub const SUPPLIERS: &str = "2100";
/// The owner's money in the business.
pub const CAPITAL: &str = "3000";
/// Money earned from selling.
pub const SALES: &str = "4000";
/// Money spent that is not stock.
pub const EXPENSES: &str = "5000";

#[derive(Serialize, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub kind: String,
    /// Debits minus credits: what the account holds right now.
    pub balance: Decimal,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct EntryLine {
    pub id: Uuid,
    pub account_id: Uuid,
    pub code: String,
    pub name: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub memo: String,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Entry {
    pub id: Uuid,
    pub number: i64,
    #[serde(rename = "entryDate")]
    pub entry_date: NaiveDate,
    pub description: String,
    pub source: String,
    #[serde(rename = "sourceId")]
    pub source_id: Option<Uuid>,
    #[serde(rename = "createdAt")]
    pub created_at: DateTime<Utc>,
    #[serde(skip)]
    pub total: Decimal,
}

#[derive(Serialize)]
pub struct EntryWithLines {
    #[serde(flatten)]
    pub entry: Entry,
    pub lines: Vec<EntryLine>,
}

#[derive(Deserialize)]
pub struct ListEntriesQuery {
    pub limit: Option<i64>,
    pub source: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateEntryRequest {
    pub description: String,
    #[serde(rename = "entryDate")]
    pub entry_date: Option<NaiveDate>,
    pub lines: Vec<CreateEntryLine>,
}

#[derive(Deserialize)]
pub struct CreateEntryLine {
    /// Account code, e.g. "1100".
    pub account: String,
    #[serde(default)]
    pub debit: Decimal,
    #[serde(default)]
    pub credit: Decimal,
    #[serde(default)]
    pub memo: String,
}

/// One side of an entry, written by a business action rather than a person.
pub struct Posting {
    pub account: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub memo: String,
}

impl Posting {
    pub fn debit(account: &str, amount: Decimal, memo: &str) -> Self {
        Self {
            account: account.to_string(),
            debit: amount,
            credit: Decimal::ZERO,
            memo: memo.to_string(),
        }
    }

    pub fn credit(account: &str, amount: Decimal, memo: &str) -> Self {
        Self {
            account: account.to_string(),
            debit: Decimal::ZERO,
            credit: amount,
            memo: memo.to_string(),
        }
    }
}

/// Write one balanced entry and its lines.
///
/// Callers pass the connection they already hold, so the entry lands in the same
/// transaction as the thing that caused it: a sale without its entry, or an entry
/// without its sale, cannot happen.
pub async fn post(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    entry_date: NaiveDate,
    description: &str,
    source: &str,
    source_id: Option<Uuid>,
    created_by: Option<Uuid>,
    postings: &[Posting],
) -> ApiResult<Uuid> {
    if postings.is_empty() {
        return Err(ApiError::BadRequest("an entry needs at least one line".to_string()));
    }

    let number: i64 = sqlx::query_scalar(
        "select coalesce(max(number), 0) + 1 from journal_entries where tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_one(&mut *conn)
    .await?;

    let id: Uuid = sqlx::query_scalar(
        "insert into journal_entries \
            (tenant_id, number, entry_date, description, source, source_id, created_by) \
         values ($1, $2, $3, $4, $5, $6, $7) returning id",
    )
    .bind(tenant_id)
    .bind(number)
    .bind(entry_date)
    .bind(description)
    .bind(source)
    .bind(source_id)
    .bind(created_by)
    .fetch_one(&mut *conn)
    .await?;

    for posting in postings {
        let account_id: Uuid = sqlx::query_scalar(
            "select id from accounts where tenant_id = $1 and code = $2",
        )
        .bind(tenant_id)
        .bind(&posting.account)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| {
            ApiError::BadRequest(format!("account {} is not in this shop's chart", posting.account))
        })?;

        sqlx::query(
            "insert into journal_lines (entry_id, account_id, debit, credit, memo) \
             values ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(account_id)
        .bind(posting.debit)
        .bind(posting.credit)
        .bind(&posting.memo)
        .execute(&mut *conn)
        .await?;
    }

    Ok(id)
}

/// Drop the entry a deleted business record posted, so the journal never keeps a
/// movement the shop has removed.
pub async fn remove_source(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    source: &str,
    source_id: Uuid,
) -> ApiResult<()> {
    sqlx::query(
        "delete from journal_entries where tenant_id = $1 and source = $2 and source_id = $3",
    )
    .bind(tenant_id)
    .bind(source)
    .bind(source_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

const ENTRY_COLUMNS: &str = "e.id, e.number, e.entry_date, e.description, e.source, e.source_id, \
     e.created_at, (select coalesce(sum(l.debit), 0) from journal_lines l where l.entry_id = e.id) as total";

async fn list_accounts(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<Vec<Account>>> {
    let rows = sqlx::query_as::<_, Account>(
        "select a.id, a.code, a.name, a.kind, \
            coalesce((select sum(l.debit - l.credit) from journal_lines l where l.account_id = a.id), 0) as balance \
         from accounts a where a.tenant_id = $1 order by a.code",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(Json(rows))
}

async fn list_entries(
    State(state): State<V1State>,
    user: AuthUser,
    Query(query): Query<ListEntriesQuery>,
) -> ApiResult<Json<Vec<EntryWithLines>>> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let source = query
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let entries = sqlx::query_as::<_, Entry>(&format!(
        "select {ENTRY_COLUMNS} from journal_entries e \
         where e.tenant_id = $1 and ($2::text is null or e.source = $2) \
         order by e.entry_date desc, e.number desc limit $3"
    ))
    .bind(user.tenant_id)
    .bind(source)
    .bind(limit)
    .fetch_all(&state.pg)
    .await?;

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let lines = lines_for(&state, entry.id).await?;
        out.push(EntryWithLines { entry, lines });
    }
    Ok(Json(out))
}

async fn get_entry(
    State(state): State<V1State>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<EntryWithLines>> {
    let entry = sqlx::query_as::<_, Entry>(&format!(
        "select {ENTRY_COLUMNS} from journal_entries e where e.id = $1 and e.tenant_id = $2"
    ))
    .bind(id)
    .bind(user.tenant_id)
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("entry not found".to_string()))?;

    let lines = lines_for(&state, entry.id).await?;
    Ok(Json(EntryWithLines { entry, lines }))
}

async fn lines_for(state: &V1State, entry_id: Uuid) -> ApiResult<Vec<EntryLine>> {
    let lines = sqlx::query_as::<_, EntryLine>(
        "select l.id, l.account_id, a.code, a.name, l.debit, l.credit, l.memo \
         from journal_lines l join accounts a on a.id = l.account_id \
         where l.entry_id = $1 order by l.id",
    )
    .bind(entry_id)
    .fetch_all(&state.pg)
    .await?;
    Ok(lines)
}

/// A hand-written entry: two sides the shop's own actions did not produce.
async fn create_entry(
    State(state): State<V1State>,
    user: AuthUser,
    Json(body): Json<CreateEntryRequest>,
) -> ApiResult<Json<EntryWithLines>> {
    let description = body.description.trim();
    if description.is_empty() {
        return Err(ApiError::BadRequest("a description is required".to_string()));
    }
    if body.lines.len() < 2 {
        return Err(ApiError::BadRequest(
            "an entry needs at least two lines".to_string(),
        ));
    }

    let mut postings = Vec::with_capacity(body.lines.len());
    for line in &body.lines {
        let code = line.account.trim();
        if code.is_empty() {
            return Err(ApiError::BadRequest("every line needs an account".to_string()));
        }
        if line.debit < Decimal::ZERO || line.credit < Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "a line cannot be negative; use the other side".to_string(),
            ));
        }
        if line.debit > Decimal::ZERO && line.credit > Decimal::ZERO {
            return Err(ApiError::BadRequest(
                "a line is either a debit or a credit, not both".to_string(),
            ));
        }
        if line.debit == Decimal::ZERO && line.credit == Decimal::ZERO {
            return Err(ApiError::BadRequest("a line needs an amount".to_string()));
        }
        postings.push(Posting {
            account: code.to_string(),
            debit: line.debit,
            credit: line.credit,
            memo: line.memo.trim().to_string(),
        });
    }

    let debits: Decimal = postings.iter().map(|p| p.debit).sum();
    let credits: Decimal = postings.iter().map(|p| p.credit).sum();
    if debits != credits {
        return Err(ApiError::BadRequest(format!(
            "the entry does not balance: debit {debits} credit {credits}"
        )));
    }

    let entry_date = body.entry_date.unwrap_or_else(|| Utc::now().date_naive());
    let mut tx = state.pg.begin().await?;
    let id = post(
        &mut tx,
        user.tenant_id,
        entry_date,
        description,
        "manual",
        None,
        Some(user.id),
        &postings,
    )
    .await?;
    tx.commit().await?;

    get_entry(State(state), user, Path(id)).await
}

/// One line of an account's ledger, with the balance as it stood after that line.
#[derive(Serialize)]
pub struct LedgerLine {
    #[serde(rename = "entryId")]
    pub entry_id: Uuid,
    pub number: i64,
    pub date: NaiveDate,
    pub description: String,
    pub source: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub running: Decimal,
}

#[derive(Serialize)]
pub struct Ledger {
    pub account: Account,
    pub lines: Vec<LedgerLine>,
    /// Where the account stands now, on its natural side.
    pub closing: Decimal,
}

#[derive(Serialize)]
pub struct BalanceSheet {
    pub assets: Decimal,
    pub liabilities: Decimal,
    pub equity: Decimal,
    pub revenue: Decimal,
    pub expenses: Decimal,
    /// What the shop earned: revenue minus expenses.
    pub profit: Decimal,
    /// Assets against liabilities, equity and the profit so far. A shopkeeper can
    /// see at a glance that the two sides agree.
    pub balanced: bool,
}

/// Credit-normal accounts read the other way round, so capital is never shown as a minus.
fn natural(kind: &str, value: Decimal) -> Decimal {
    let shown = match kind {
        "liability" | "equity" | "revenue" => -value,
        _ => value,
    };
    // A credit-normal account with nothing in it would otherwise read as -0.
    if shown.is_zero() {
        Decimal::ZERO
    } else {
        shown
    }
}

async fn get_ledger(
    State(state): State<V1State>,
    user: AuthUser,
    Path(code): Path<String>,
) -> ApiResult<Json<Ledger>> {
    let account = sqlx::query_as::<_, Account>(
        "select a.id, a.code, a.name, a.kind, \
            coalesce((select sum(l.debit - l.credit) from journal_lines l where l.account_id = a.id), 0) as balance \
         from accounts a where a.tenant_id = $1 and a.code = $2",
    )
    .bind(user.tenant_id)
    .bind(code.trim())
    .fetch_optional(&state.pg)
    .await?
    .ok_or_else(|| ApiError::NotFound("account not found".to_string()))?;

    #[derive(sqlx::FromRow)]
    struct Row {
        entry_id: Uuid,
        number: i64,
        date: NaiveDate,
        description: String,
        source: String,
        debit: Decimal,
        credit: Decimal,
    }

    let rows = sqlx::query_as::<_, Row>(
        "select e.id as entry_id, e.number, e.entry_date as date, e.description, e.source, \
                l.debit, l.credit \
         from journal_lines l join journal_entries e on e.id = l.entry_id \
         where e.tenant_id = $1 and l.account_id = $2 \
         order by e.entry_date, e.number, l.id",
    )
    .bind(user.tenant_id)
    .bind(account.id)
    .fetch_all(&state.pg)
    .await?;

    let credit_normal = matches!(account.kind.as_str(), "liability" | "equity" | "revenue");
    let mut running = Decimal::ZERO;
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let step = if credit_normal {
            row.credit - row.debit
        } else {
            row.debit - row.credit
        };
        running += step;
        lines.push(LedgerLine {
            entry_id: row.entry_id,
            number: row.number,
            date: row.date,
            description: row.description,
            source: row.source,
            debit: row.debit,
            credit: row.credit,
            running,
        });
    }

    Ok(Json(Ledger {
        account,
        lines,
        closing: running,
    }))
}

async fn get_balance_sheet(
    State(state): State<V1State>,
    user: AuthUser,
) -> ApiResult<Json<BalanceSheet>> {
    let rows = sqlx::query_as::<_, Account>(
        "select a.id, a.code, a.name, a.kind, \
            coalesce((select sum(l.debit - l.credit) from journal_lines l where l.account_id = a.id), 0) as balance \
         from accounts a where a.tenant_id = $1",
    )
    .bind(user.tenant_id)
    .fetch_all(&state.pg)
    .await?;

    let mut sheet = BalanceSheet {
        assets: Decimal::ZERO,
        liabilities: Decimal::ZERO,
        equity: Decimal::ZERO,
        revenue: Decimal::ZERO,
        expenses: Decimal::ZERO,
        profit: Decimal::ZERO,
        balanced: true,
    };
    for account in rows {
        let value = natural(&account.kind, account.balance);
        match account.kind.as_str() {
            "asset" => sheet.assets += value,
            "liability" => sheet.liabilities += value,
            "equity" => sheet.equity += value,
            "revenue" => sheet.revenue += value,
            "expense" => sheet.expenses += value,
            _ => {}
        }
    }
    sheet.profit = sheet.revenue - sheet.expenses;
    sheet.balanced = sheet.assets == sheet.liabilities + sheet.equity + sheet.profit;

    Ok(Json(sheet))
}
