-- Every change to a stock level, recorded.
--
-- The level on stock_levels stays the fast answer to "how much is there", and
-- this table says how it got there: what moved, in which direction, why and by
-- whom. Both are written in one transaction, so the ledger and the balance
-- cannot disagree. A delta is never zero, because a movement that changes
-- nothing is not a movement.

create table stock_movements (
    id           uuid primary key default gen_random_uuid(),
    tenant_id    uuid not null references tenants (id) on delete cascade,
    warehouse_id uuid not null references warehouses (id) on delete cascade,
    product_id   uuid not null references products (id) on delete cascade,
    delta        numeric(14, 3) not null check (delta <> 0),
    reason       text not null check (length(trim(reason)) > 0),
    note         text,
    created_by   uuid references users (id) on delete set null,
    created_at   timestamptz not null default now()
);

create index stock_movements_tenant_created_idx on stock_movements (tenant_id, created_at desc);
create index stock_movements_product_created_idx on stock_movements (product_id, created_at desc);
