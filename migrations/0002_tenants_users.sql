-- Tenants, users and roles.
--
-- A tenant is one shop. Every user belongs to exactly one tenant, and the role
-- lives on the user row so authority can change without reissuing tokens.

create extension if not exists citext;

create type user_role as enum ('OWNER', 'ADMIN', 'MANAGER', 'STAFF');

create table tenants (
    id         uuid primary key default gen_random_uuid(),
    name       text not null check (length(trim(name)) > 0),
    slug       citext not null unique check (slug ~ '^[a-z0-9-]+$'),
    created_at timestamptz not null default now()
);

create table users (
    id            uuid primary key default gen_random_uuid(),
    tenant_id     uuid not null references tenants (id) on delete cascade,
    email         citext not null unique,
    password_hash text not null,
    name          text,
    role          user_role not null default 'STAFF',
    is_active     boolean not null default true,
    can_deferred  boolean not null default false,
    created_at    timestamptz not null default now(),
    updated_at    timestamptz not null default now(),
    deleted_at    timestamptz
);

create index users_tenant_id_idx on users (tenant_id);

-- One owner per tenant, soft-deleted rows aside. A second owner would make
-- "only an OWNER may change a role" ambiguous.
create unique index users_one_owner_per_tenant
    on users (tenant_id)
    where role = 'OWNER' and deleted_at is null;
