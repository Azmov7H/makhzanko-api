-- Inventory counts: what the books say against what was actually on the shelf.
--
-- A count belongs to one warehouse and one day. Each line keeps the quantity the
-- books expected at the moment the count was opened, and the quantity that was
-- actually counted. Keeping the expected number frozen is the whole point: if it
-- moved with the stock afterwards, the difference the shopkeeper signed off would
-- silently change under him.

create table inventory_counts (
    id           uuid primary key default gen_random_uuid(),
    tenant_id    uuid not null references tenants (id) on delete cascade,
    warehouse_id uuid not null references warehouses (id) on delete restrict,
    count_date   date not null default current_date,
    note         text,
    -- Set when the count is signed off. A count that is only saved is a draft and
    -- touches nothing; closing it is what moves the shelf.
    closed_at    timestamptz,
    created_by   uuid references users (id) on delete set null,
    created_at   timestamptz not null default now()
);

create index inventory_counts_tenant_created_idx on inventory_counts (tenant_id, created_at desc);
create index inventory_counts_warehouse_idx on inventory_counts (warehouse_id);

create table inventory_count_lines (
    id          uuid primary key default gen_random_uuid(),
    count_id    uuid not null references inventory_counts (id) on delete cascade,
    product_id  uuid not null references products (id) on delete restrict,
    expected    numeric(14, 3) not null default 0,
    counted     numeric(14, 3) check (counted >= 0),
    -- Filled at sign-off. Stock can move while a count is open, so the honest
    -- adjustment is what was counted against what the shelf held at that moment,
    -- not against the quantity frozen when the count was opened.
    live_at_close numeric(14, 3),
    adjustment    numeric(14, 3),
    unique (count_id, product_id)
);

create index inventory_count_lines_count_idx on inventory_count_lines (count_id);
