-- Returns: what came back from a sale, why, and how the shop settled it.
--
-- A return is its own document, never an edit of the sale. It points at the
-- sale and at the exact sale lines it gives back, keeps the price they were
-- sold at, and records how the money went back: against what the customer owes,
-- out of the till, or a mix of both when the credit cannot cancel more debt
-- than the sale actually left unpaid.

create table sale_returns (
    id         uuid primary key default gen_random_uuid(),
    tenant_id  uuid not null references tenants (id) on delete cascade,
    sale_id    uuid not null references sales (id) on delete restrict,
    number     bigint not null check (number > 0),
    total      numeric(14, 2) not null default 0 check (total >= 0),
    credited   numeric(14, 2) not null default 0 check (credited >= 0),
    cash       numeric(14, 2) not null default 0 check (cash >= 0),
    method     text not null check (method in ('credit', 'cash')),
    reason     text,
    created_by uuid references users (id) on delete set null,
    created_at timestamptz not null default now(),
    unique (tenant_id, number)
);

create index sale_returns_tenant_created_idx on sale_returns (tenant_id, created_at desc);
create index sale_returns_sale_idx on sale_returns (sale_id);

create table sale_return_items (
    id           uuid primary key default gen_random_uuid(),
    return_id    uuid not null references sale_returns (id) on delete cascade,
    sale_item_id uuid not null references sale_items (id) on delete restrict,
    product_id   uuid not null references products (id) on delete restrict,
    quantity     numeric(14, 3) not null check (quantity > 0),
    unit_price   numeric(12, 2) not null check (unit_price >= 0),
    line_total   numeric(14, 2) not null check (line_total >= 0)
);

create index sale_return_items_return_idx on sale_return_items (return_id);
create index sale_return_items_sale_item_idx on sale_return_items (sale_item_id);
