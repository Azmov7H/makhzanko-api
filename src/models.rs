use chrono::NaiveDateTime;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

// ─── Enums & Traits ────────────────────────────────────────

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct PaginationQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// Maps to Prisma Role enum
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Role {
    Owner,
    Admin,
    Manager,
    Staff,
}

impl Role {
    /// Parse a role from the string stored in MongoDB (and used on the wire),
    /// e.g. "OWNER". Anything unrecognised is `None` so callers can reject it
    /// instead of silently downgrading or upgrading the user.
    pub fn from_stored_str(value: &str) -> Option<Role> {
        match value {
            "OWNER" => Some(Role::Owner),
            "ADMIN" => Some(Role::Admin),
            "MANAGER" => Some(Role::Manager),
            "STAFF" => Some(Role::Staff),
            _ => None,
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Role::Owner => write!(f, "OWNER"),
            Role::Admin => write!(f, "ADMIN"),
            Role::Manager => write!(f, "MANAGER"),
            Role::Staff => write!(f, "STAFF"),
        }
    }
}

/// Maps to Prisma AccountType enum
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AccountType {
    Asset,
    Liability,
    Equity,
    Revenue,
    Expense,
}

/// Maps to Prisma PaymentType enum
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentType {
    Cash,
    BankTransfer,
    Deferred,
}

/// Maps to Prisma AIDialect enum
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AiDialect {
    Fusha,
    Egyptian,
    Saudi,
    Emirati,
}

// ─── Database Models ─────────────────────────────────────

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub slug: String,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "updatedAt")]
    pub updated_at: NaiveDateTime,
    pub currency: String,
    #[serde(rename = "aiDialect")]
    pub ai_dialect: AiDialect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    #[serde(rename = "_id")]
    pub id: String,
    pub email: String,
    #[serde(alias = "password_hash", alias = "password", rename = "passwordHash", default)]
    pub password_hash: Option<String>,
    pub name: Option<String>,
    pub role: Role,
    #[serde(rename = "isActive")]
    pub is_active: bool,
    #[serde(rename = "deletedAt")]
    pub deleted_at: Option<NaiveDateTime>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "updatedAt")]
    pub updated_at: NaiveDateTime,
    #[serde(rename = "canDeferred")]
    pub can_deferred: bool,
}

/// Safe user struct without password hash
#[derive(Debug, Clone, Serialize)]
pub struct UserSafe {
    #[serde(rename = "_id")]
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub role: Role,
    #[serde(rename = "isActive")]
    pub is_active: bool,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "canDeferred")]
    pub can_deferred: bool,
}

impl From<User> for UserSafe {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            email: u.email,
            name: u.name,
            role: u.role,
            is_active: u.is_active,
            tenant_id: u.tenant_id,
            created_at: u.created_at,
            can_deferred: u.can_deferred,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Product {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub sku: String,
    pub description: Option<String>,
    pub price: Decimal,
    pub cost: Decimal,
    #[serde(rename = "minStock")]
    pub min_stock: i32,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Customer {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    #[serde(rename = "creditLimit")]
    pub credit_limit: Decimal,
    pub notes: Option<String>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "updatedAt")]
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Supplier {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    #[serde(rename = "creditLimit")]
    pub credit_limit: Decimal,
    pub notes: Option<String>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "updatedAt")]
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warehouse {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    pub location: Option<String>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    #[serde(rename = "_id")]
    pub id: String,
    pub code: String,
    pub name: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "type")]
    pub account_type: AccountType,
}

// ─── Default Chart of Accounts ───────────────────────────

pub struct DefaultAccount {
    pub code: &'static str,
    pub name: &'static str,
    pub account_type: &'static str,
}

pub const DEFAULT_ACCOUNTS: &[DefaultAccount] = &[
    // Assets
    DefaultAccount { code: "1001", name: "Cash", account_type: "ASSET" },
    DefaultAccount { code: "1002", name: "Bank", account_type: "ASSET" },
    DefaultAccount { code: "1200", name: "Accounts Receivable", account_type: "ASSET" },
    DefaultAccount { code: "1300", name: "Inventory", account_type: "ASSET" },
    // Liabilities
    DefaultAccount { code: "2001", name: "Accounts Payable", account_type: "LIABILITY" },
    DefaultAccount { code: "2002", name: "Sales Tax Payable", account_type: "LIABILITY" },
    // Equity
    DefaultAccount { code: "3001", name: "Owner's Equity", account_type: "EQUITY" },
    // Revenue
    DefaultAccount { code: "4001", name: "Sales Revenue", account_type: "REVENUE" },
    // Expenses
    DefaultAccount { code: "5001", name: "Cost of Goods Sold", account_type: "EXPENSE" },
    DefaultAccount { code: "5100", name: "Rent Expense", account_type: "EXPENSE" },
    DefaultAccount { code: "5200", name: "Utilities Expense", account_type: "EXPENSE" },
    DefaultAccount { code: "5300", name: "Salaries Expense", account_type: "EXPENSE" },
    DefaultAccount { code: "5999", name: "General Expense", account_type: "EXPENSE" },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sale {
    #[serde(rename = "_id")]
    pub id: String,
    pub number: i32,
    pub total: Decimal,
    pub status: String,
    pub date: NaiveDateTime,
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "customerId")]
    pub customer_id: Option<String>,
    #[serde(rename = "amountPaid")]
    pub amount_paid: Decimal,
    #[serde(rename = "paymentType")]
    pub payment_type: PaymentType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurchaseOrder {
    #[serde(rename = "_id")]
    pub id: String,
    pub number: i32,
    #[serde(rename = "supplierName")]
    pub supplier_name: Option<String>,
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<String>,
    pub total: Decimal,
    pub date: NaiveDateTime,
    pub status: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "warehouseId")]
    pub warehouse_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expense {
    #[serde(rename = "_id")]
    pub id: String,
    pub description: String,
    pub amount: Decimal,
    pub date: NaiveDateTime,
    pub category: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installment {
    #[serde(rename = "_id")]
    pub id: String,
    pub amount: Decimal,
    #[serde(rename = "dueDate")]
    pub due_date: NaiveDateTime,
    #[serde(rename = "paidAt")]
    pub paid_at: Option<NaiveDateTime>,
    pub status: String,
    pub notes: Option<String>,
    #[serde(rename = "customerId")]
    pub customer_id: Option<String>,
    #[serde(rename = "supplierId")]
    pub supplier_id: Option<String>,
    #[serde(rename = "saleId")]
    pub sale_id: Option<String>,
    #[serde(rename = "purchaseId")]
    pub purchase_id: Option<String>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TransactionType {
    Debit,
    Credit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    #[serde(rename = "_id")]
    pub id: String,
    pub date: NaiveDateTime,
    pub description: String,
    pub reference: Option<String>,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    #[serde(rename = "_id")]
    pub id: String,
    pub amount: Decimal,
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "journalEntryId")]
    pub journal_entry_id: String,
    #[serde(rename = "type")]
    pub transaction_type: TransactionType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "userId")]
    pub user_id: Option<String>,
    pub title: String,
    pub message: String,
    #[serde(rename = "type")]
    pub notif_type: String,
    pub status: String,
    pub link: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
    #[serde(rename = "updatedAt")]
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityLog {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    pub action: String,
    pub resource: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub ip: Option<String>,
    #[serde(rename = "userAgent")]
    pub user_agent: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: NaiveDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_stored_role() {
        assert_eq!(Role::from_stored_str("OWNER"), Some(Role::Owner));
        assert_eq!(Role::from_stored_str("ADMIN"), Some(Role::Admin));
        assert_eq!(Role::from_stored_str("MANAGER"), Some(Role::Manager));
        assert_eq!(Role::from_stored_str("STAFF"), Some(Role::Staff));
    }

    #[test]
    fn rejects_unknown_or_miscased_roles() {
        assert_eq!(Role::from_stored_str("owner"), None);
        assert_eq!(Role::from_stored_str("SUPERADMIN"), None);
        assert_eq!(Role::from_stored_str(""), None);
    }

    #[test]
    fn stored_string_round_trips() {
        for role in [Role::Owner, Role::Admin, Role::Manager, Role::Staff] {
            assert_eq!(Role::from_stored_str(&role.to_string()), Some(role));
        }
    }
}
