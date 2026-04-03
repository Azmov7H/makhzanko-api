use mongodb::{Client, Database as MongoDatabase, options::ClientOptions};

/// Database wrapper holding the mongodb client and default database
#[derive(Clone)]
pub struct Database {
    pub client: Client,
    pub db: MongoDatabase,
}

impl Database {
    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, mongodb::error::Error> {
        let mut client_options = ClientOptions::parse(database_url).await?;
        client_options.max_pool_size = Some(max_connections);

        let db_name = client_options.default_database.clone().unwrap_or_else(|| "makhzanko".to_string());
        let client = Client::with_options(client_options)?;
        let db = client.database(&db_name);

        Ok(Self { client, db })
    }

    pub async fn init_indexes(&self) -> mongodb::error::Result<()> {
        use mongodb::IndexModel;
        use mongodb::bson::doc;
        
        // Users: unique email, index on tenantId
        let users = self.db.collection::<crate::models::User>("User");
        users.create_index(IndexModel::builder().keys(doc! { "email": 1 }).options(mongodb::options::IndexOptions::builder().unique(true).build()).build()).await?;
        users.create_index(IndexModel::builder().keys(doc! { "tenantId": 1 }).build()).await?;

        // Global Tenant Slug
        let tenants = self.db.collection::<crate::models::Tenant>("Tenant");
        tenants.create_index(IndexModel::builder().keys(doc! { "slug": 1 }).options(mongodb::options::IndexOptions::builder().unique(true).build()).build()).await?;

        // Products: tenantId + sku (unique per tenant)
        let products = self.db.collection::<crate::models::Product>("Product");
        products.create_index(IndexModel::builder().keys(doc! { "tenantId": 1, "sku": 1 }).options(mongodb::options::IndexOptions::builder().unique(true).build()).build()).await?;

        // Sales, Purchases, etc: Index on tenantId + date for fast reporting
        for coll_name in ["Sale", "PurchaseOrder", "Expense", "Invoice", "JournalEntry"] {
            let coll = self.db.collection::<mongodb::bson::Document>(coll_name);
            coll.create_index(IndexModel::builder().keys(doc! { "tenantId": 1, "date": -1 }).build()).await?;
        }

        // Stock: composite index for lookup
        let stock = self.db.collection::<mongodb::bson::Document>("Stock");
        stock.create_index(IndexModel::builder().keys(doc! { "warehouseId": 1, "productId": 1, "tenantId": 1 }).options(mongodb::options::IndexOptions::builder().unique(true).build()).build()).await?;

        Ok(())
    }
}
