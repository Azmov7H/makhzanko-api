-- Setup high performance indexing for typical SaaS querying bottlenecks

-- 1. Tenants are the partition key effectively. Indexing tenant_id is critical for ALL queries.
CREATE INDEX IF NOT EXISTS idx_customer_tenant_name ON "Customer"("tenantId", "name");
CREATE INDEX IF NOT EXISTS idx_product_tenant_sku ON "Product"("tenantId", "sku");

-- 2. Sales are queried heavily by date and tenant.
CREATE INDEX IF NOT EXISTS idx_sale_tenant_date ON "Sale"("tenantId", "date" DESC);
CREATE INDEX IF NOT EXISTS idx_sale_tenant_user_date ON "Sale"("tenantId", "userId", "date" DESC);

-- 3. Sales join with SaleItems frequently on saleId.
CREATE INDEX IF NOT EXISTS idx_saleitem_sale_id ON "SaleItem"("saleId");

-- 4. Invoices
CREATE INDEX IF NOT EXISTS idx_invoice_tenant_date ON "Invoice"("tenantId", "createdAt" DESC);
CREATE INDEX IF NOT EXISTS idx_invoice_sale_id ON "Invoice"("saleId");

-- 5. Stock Movements
CREATE INDEX IF NOT EXISTS idx_stock_tenant_product ON "Stock"("tenantId", "productId");
CREATE INDEX IF NOT EXISTS idx_stock_warehouse_product ON "Stock"("warehouseId", "productId");

-- 6. Activity Logs (Usually append-only, but often queried for recent actions)
CREATE INDEX IF NOT EXISTS idx_activitylog_tenant_date ON "ActivityLog"("tenantId", "createdAt" DESC);
