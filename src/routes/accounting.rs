use axum::{
    extract::{Extension, Path, Query, State},
    routing::get,
    Json, Router,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use futures_util::TryStreamExt;
use mongodb::bson::doc;

use crate::AppState;
use crate::auth::middleware::TenantContext;
use crate::errors::{ApiError, ApiResult};
use crate::models::{Account, JournalEntry, Transaction, TransactionType};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/accounts", get(list_accounts))
        .route("/api/journal-entries", get(list_journal_entries).post(create_journal_entry))
        .route("/api/journal-entries/{id}", get(get_journal_entry))
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

async fn list_accounts(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<Account>>> {
    let accounts_col = state.db.db.collection::<Account>("Account");
    let mut cursor = accounts_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "code": 1 })
        .await
        .map_err(ApiError::Database)?;

    let mut accounts = Vec::new();
    while let Ok(Some(a)) = cursor.try_next().await {
        accounts.push(a);
    }

    Ok(Json(accounts))
}

async fn list_journal_entries(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<Vec<JournalEntry>>> {
    let limit = query.limit.unwrap_or(50).min(100);
    let offset = (query.page.unwrap_or(1) - 1) * limit;

    let journal_col = state.db.db.collection::<JournalEntry>("JournalEntry");
    let mut cursor = journal_col
        .find(doc! { "tenantId": &ctx.tenant_id })
        .sort(doc! { "date": -1 })
        .skip(offset as u64)
        .limit(limit as i64)
        .await
        .map_err(ApiError::Database)?;

    let mut entries = Vec::new();
    while let Ok(Some(e)) = cursor.try_next().await {
        entries.push(e);
    }

    Ok(Json(entries))
}

#[derive(Serialize)]
pub struct JournalEntryDetails {
    #[serde(flatten)]
    pub entry: JournalEntry,
    pub transactions: Vec<Transaction>,
}

async fn get_journal_entry(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Extension(ctx): Extension<TenantContext>,
) -> ApiResult<Json<JournalEntryDetails>> {
    let journal_col = state.db.db.collection::<JournalEntry>("JournalEntry");
    let entry = journal_col
        .find_one(doc! { "_id": &id, "tenantId": &ctx.tenant_id })
        .await
        .map_err(ApiError::Database)?
        .ok_or_else(|| ApiError::NotFound("Journal Entry not found".to_string()))?;

    let tx_col = state.db.db.collection::<Transaction>("Transaction");
    let mut cursor = tx_col
        .find(doc! { "journalEntryId": &id })
        .await
        .map_err(ApiError::Database)?;

    let mut transactions = Vec::new();
    while let Ok(Some(t)) = cursor.try_next().await {
        transactions.push(t);
    }

    Ok(Json(JournalEntryDetails { entry, transactions }))
}

#[derive(Deserialize)]
pub struct CreateTransactionRequest {
    #[serde(rename = "accountId")]
    pub account_id: String,
    pub amount: f64,
    #[serde(rename = "type")]
    pub transaction_type: TransactionType,
}

#[derive(Deserialize)]
pub struct CreateJournalEntryRequest {
    pub description: String,
    pub reference: Option<String>,
    pub transactions: Vec<CreateTransactionRequest>,
}

async fn create_journal_entry(
    State(state): State<AppState>,
    Extension(ctx): Extension<TenantContext>,
    Json(body): Json<CreateJournalEntryRequest>,
) -> ApiResult<Json<JournalEntryDetails>> {
    if body.transactions.is_empty() {
        return Err(ApiError::BadRequest("Transactions cannot be empty".to_string()));
    }

    let mut debits = 0.0;
    let mut credits = 0.0;

    for tx in &body.transactions {
        match tx.transaction_type {
            TransactionType::Debit => debits += tx.amount,
            TransactionType::Credit => credits += tx.amount,
        }
    }

    if (debits - credits).abs() > 0.001 {
        return Err(ApiError::BadRequest("Debits and credits must balance".to_string()));
    }

    let entry_id = crate::routes::auth_routes::generate_cuid_public();

    let entry = JournalEntry {
        id: entry_id.clone(),
        date: chrono::Utc::now().naive_utc(),
        description: body.description.clone(),
        reference: body.reference.clone(),
        tenant_id: ctx.tenant_id.clone(),
    };

    let journal_col = state.db.db.collection::<JournalEntry>("JournalEntry");
    journal_col.insert_one(&entry).await.map_err(ApiError::Database)?;

    let tx_col = state.db.db.collection::<Transaction>("Transaction");
    let mut created_transactions = Vec::new();

    for req_tx in &body.transactions {
        let tx_id = crate::routes::auth_routes::generate_cuid_public();
        
        let tx = Transaction {
            id: tx_id.clone(),
            amount: Decimal::from_f64_retain(req_tx.amount).unwrap_or_default(),
            account_id: req_tx.account_id.clone(),
            journal_entry_id: entry_id.clone(),
            transaction_type: req_tx.transaction_type.clone(),
        };

        match tx_col.insert_one(&tx).await {
            Ok(_) => created_transactions.push(tx),
            Err(e) => {
                // Warning: no robust rollback here in standalone mode
                tracing::error!("Failed to manually rollback transaction inserts: {:?}", e);
                return Err(ApiError::Database(e));
            }
        }
    }

    Ok(Json(JournalEntryDetails {
        entry,
        transactions: created_transactions,
    }))
}
