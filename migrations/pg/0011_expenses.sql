-- Expenses: money the shop spent that is not stock.
--
-- Same shape as customers and suppliers, tenant-scoped. The category set is the
-- one the old screen used, so a shop's habits carry over unchanged.

create table expenses (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    amount numeric(14, 3) not null check (amount > 0),
    category text not null check (
        category in ('RENT', 'UTILITIES', 'SALARIES', 'MARKETING', 'MAINTENANCE', 'SUPPLIES', 'OTHER')
    ),
    description text not null check (length(trim(description)) > 0),
    spent_at date not null default current_date,
    note text,
    created_by uuid references users (id) on delete set null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);

create index expenses_tenant_spent_idx on expenses (tenant_id, spent_at desc);
