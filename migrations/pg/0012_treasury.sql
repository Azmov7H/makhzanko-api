-- Treasury: cash in hand, moved without a sale or a purchase.
--
-- One row per movement. Money in raises the balance, money out lowers it, and
-- the balance is always summed from these rows so it cannot drift out of step.

create table cash_movements (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    direction text not null check (direction in ('in', 'out')),
    amount numeric(14, 3) not null check (amount > 0),
    description text not null default '',
    moved_at date not null default current_date,
    created_by uuid references users (id) on delete set null,
    created_at timestamptz not null default now()
);

create index cash_movements_tenant_moved_idx on cash_movements (tenant_id, moved_at desc);
