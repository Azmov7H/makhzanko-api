-- The people and companies a shop buys from.
--
-- Deliberately the same shape as customers: a supplier is a contact the shop
-- keeps, and purchases will point at this row.

create table suppliers (
    id         uuid primary key default gen_random_uuid(),
    tenant_id  uuid not null references tenants (id) on delete cascade,
    name       text not null check (length(trim(name)) > 0),
    phone      text,
    email      text,
    address    text,
    notes      text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);

create index suppliers_tenant_id_idx on suppliers (tenant_id);
