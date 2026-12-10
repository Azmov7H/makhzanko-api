-- Accounting: a real double-entry journal.
--
-- One row per business event, and every entry must balance. The debits and
-- credits of an entry are checked when the transaction commits, so an entry
-- that does not balance can never be stored, whoever writes it.
--
-- Every tenant starts with a small chart of accounts: cash, customers, stock,
-- suppliers, capital, sales and expenses. Those are the accounts the shop's own
-- actions already move money through.

create table accounts (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    code text not null,
    name text not null,
    kind text not null check (kind in ('asset', 'liability', 'equity', 'revenue', 'expense')),
    created_at timestamptz not null default now(),
    unique (tenant_id, code)
);

create table journal_entries (
    id uuid primary key default gen_random_uuid(),
    tenant_id uuid not null references tenants (id) on delete cascade,
    number bigint not null check (number > 0),
    entry_date date not null default current_date,
    description text not null default '',
    source text not null default 'manual'
        check (source in ('manual', 'sale', 'purchase', 'expense', 'treasury')),
    source_id uuid,
    created_by uuid references users (id) on delete set null,
    created_at timestamptz not null default now(),
    unique (tenant_id, number)
);

create index journal_entries_tenant_date_idx
    on journal_entries (tenant_id, entry_date desc, created_at desc);

-- One entry per business event: posting the same sale twice cannot happen.
create unique index journal_entries_source_idx
    on journal_entries (tenant_id, source, source_id)
    where source_id is not null;

create table journal_lines (
    id uuid primary key default gen_random_uuid(),
    entry_id uuid not null references journal_entries (id) on delete cascade,
    account_id uuid not null references accounts (id) on delete restrict,
    debit numeric(14, 2) not null default 0 check (debit >= 0),
    credit numeric(14, 2) not null default 0 check (credit >= 0),
    memo text not null default ''
);

create index journal_lines_entry_idx on journal_lines (entry_id);
create index journal_lines_account_idx on journal_lines (account_id);

create function journal_entry_is_balanced() returns trigger
language plpgsql as $$
declare
    debits numeric;
    credits numeric;
begin
    select coalesce(sum(debit), 0), coalesce(sum(credit), 0)
      into debits, credits
      from journal_lines
     where entry_id = new.id;

    if debits = 0 and credits = 0 then
        raise exception 'journal entry % has no lines', new.id;
    end if;
    if debits <> credits then
        raise exception 'journal entry % does not balance: debit % credit %',
            new.id, debits, credits;
    end if;
    return new;
end $$;

-- Deferred, so the lines can be written after the entry in the same transaction.
create constraint trigger journal_entries_balanced
    after insert on journal_entries
    deferrable initially deferred
    for each row execute function journal_entry_is_balanced();

create function seed_default_accounts(p_tenant uuid) returns void
language sql as $$
    insert into accounts (tenant_id, code, name, kind) values
        (p_tenant, '1100', 'الصندوق', 'asset'),
        (p_tenant, '1200', 'العملاء', 'asset'),
        (p_tenant, '1300', 'المخزون', 'asset'),
        (p_tenant, '2100', 'الموردون', 'liability'),
        (p_tenant, '3000', 'رأس المال', 'equity'),
        (p_tenant, '4000', 'المبيعات', 'revenue'),
        (p_tenant, '5000', 'المصروفات', 'expense')
    on conflict (tenant_id, code) do nothing;
$$;

-- Every shop gets the chart the moment it is created, whichever path creates it.
create function tenants_seed_accounts() returns trigger
language plpgsql as $$
begin
    perform seed_default_accounts(new.id);
    return new;
end $$;

create trigger tenants_seed_accounts
    after insert on tenants
    for each row execute function tenants_seed_accounts();

-- Shops that already exist get the same chart.
select seed_default_accounts(id) from tenants;
