-- Installments: what a shop still has to collect from customers and to repay
-- to suppliers.
--
-- Same shape as customers and suppliers, tenant-scoped. Each row is one
-- installment with exactly one party: a customer (a collection, تحصيل) or a
-- supplier (a repayment, سداد). Settling records that the balance moved; it
-- does not take or make a payment.

create table installments (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    amount numeric(14, 3) not null check (amount > 0),
    due_date date not null,
    status text not null default 'unpaid' check (status in ('unpaid', 'paid')),
    customer_id uuid references customers (id) on delete set null,
    supplier_id uuid references suppliers (id) on delete set null,
    notes text,
    settled_at timestamptz,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    constraint installments_one_party check ((customer_id is null) <> (supplier_id is null)),
    constraint installments_settled_has_date check ((status = 'paid') = (settled_at is not null))
);

create index installments_tenant_id_idx on installments (tenant_id);
create index installments_tenant_due_idx on installments (tenant_id, due_date);
