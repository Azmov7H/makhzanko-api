-- The people a shop sells to.
--
-- A phone number identifies a customer within one tenant, so the same number
-- cannot appear twice in one shop, while shops without numbers still work: the
-- unique index only covers rows that have one.

create table customers (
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

create unique index customers_tenant_phone_idx on customers (tenant_id, phone)
    where phone is not null;

create index customers_tenant_id_idx on customers (tenant_id);
