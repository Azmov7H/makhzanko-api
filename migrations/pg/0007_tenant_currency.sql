-- The shop's currency, shown on invoices and used for totals.
--
-- Existing shops start on EGP, which is where the first real shops are.

alter table tenants
    add column if not exists currency text not null default 'EGP';

alter table tenants
    drop constraint if exists tenants_currency_check;

alter table tenants
    add constraint tenants_currency_check check (currency ~ '^[A-Z]{3}$');
