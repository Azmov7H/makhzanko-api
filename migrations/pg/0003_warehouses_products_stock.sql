-- Warehouses, products and the stock levels that join them.
--
-- A stock level is the quantity of one product in one warehouse, keyed by that
-- pair, so the same product can sit in several warehouses without duplicating
-- the product row. Quantities are numeric so fractional units (kilograms,
-- litres) are exact rather than binary fractions.

create table warehouses (
    id         uuid primary key default gen_random_uuid(),
    tenant_id  uuid not null references tenants (id) on delete cascade,
    name       text not null check (length(trim(name)) > 0),
    code       text not null check (length(trim(code)) > 0),
    created_at timestamptz not null default now(),
    unique (tenant_id, code)
);

create index warehouses_tenant_id_idx on warehouses (tenant_id);

create table products (
    id         uuid primary key default gen_random_uuid(),
    tenant_id  uuid not null references tenants (id) on delete cascade,
    sku        text not null check (length(trim(sku)) > 0),
    name       text not null check (length(trim(name)) > 0),
    unit       text not null default 'piece' check (length(trim(unit)) > 0),
    price      numeric(12, 2) not null default 0 check (price >= 0),
    created_at timestamptz not null default now(),
    unique (tenant_id, sku)
);

create index products_tenant_id_idx on products (tenant_id);

create table stock_levels (
    warehouse_id uuid not null references warehouses (id) on delete cascade,
    product_id   uuid not null references products (id) on delete cascade,
    quantity     numeric(14, 3) not null default 0 check (quantity >= 0),
    updated_at   timestamptz not null default now(),
    primary key (warehouse_id, product_id)
);

create index stock_levels_product_id_idx on stock_levels (product_id);
