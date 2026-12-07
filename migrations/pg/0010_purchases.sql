-- Purchases: what a shop bought from a supplier, and what it cost.
--
-- One purchase is written in one transaction: the stock level goes up, a
-- movement records why, and the lines keep the cost they were bought at.

create table purchases (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    supplier_id uuid not null references suppliers (id) on delete restrict,
    warehouse_id uuid not null references warehouses (id) on delete restrict,
    number bigint not null,
    total numeric(14, 3) not null check (total >= 0),
    purchased_at date not null default current_date,
    note text,
    created_by uuid references users (id) on delete set null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    unique (tenant_id, number)
);

create index purchases_tenant_created_idx on purchases (tenant_id, created_at desc);
create index purchases_supplier_idx on purchases (tenant_id, supplier_id);

create table purchase_items (
    id uuid primary key default gen_random_uuid(),
    purchase_id uuid not null references purchases (id) on delete cascade,
    product_id uuid not null references products (id) on delete restrict,
    quantity numeric(14, 3) not null check (quantity > 0),
    unit_cost numeric(14, 3) not null check (unit_cost >= 0),
    line_total numeric(14, 3) not null check (line_total >= 0)
);

create index purchase_items_purchase_idx on purchase_items (purchase_id);
