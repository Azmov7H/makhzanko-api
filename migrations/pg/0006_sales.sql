-- Sales: what left the shop, for how much, and at whose price.
--
-- A sale is a header with a total and a set of lines. Each line keeps the
-- price it was sold at, so a later price change on the product does not rewrite
-- history. The sale number counts up inside one tenant, so two shops can both
-- have sale number 1.

create table sales (
    id           uuid primary key default gen_random_uuid(),
    tenant_id    uuid not null references tenants (id) on delete cascade,
    customer_id  uuid references customers (id) on delete set null,
    warehouse_id uuid not null references warehouses (id) on delete restrict,
    number       bigint not null check (number > 0),
    total        numeric(14, 2) not null default 0 check (total >= 0),
    note         text,
    created_by   uuid references users (id) on delete set null,
    created_at   timestamptz not null default now(),
    unique (tenant_id, number)
);

create index sales_tenant_created_idx on sales (tenant_id, created_at desc);
create index sales_customer_idx on sales (customer_id);

create table sale_items (
    id         uuid primary key default gen_random_uuid(),
    sale_id    uuid not null references sales (id) on delete cascade,
    product_id uuid not null references products (id) on delete restrict,
    quantity   numeric(14, 3) not null check (quantity > 0),
    unit_price numeric(12, 2) not null check (unit_price >= 0),
    line_total numeric(14, 2) not null check (line_total >= 0)
);

create index sale_items_sale_idx on sale_items (sale_id);
