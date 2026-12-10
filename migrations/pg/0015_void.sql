-- A wrong sale or purchase is cancelled, never erased. The row stays for the
-- record, the stock goes back, and the reversal is posted against it so the
-- journal shows both the sale and its undoing.
alter table sales add column if not exists voided_at timestamptz;
alter table sales add column if not exists voided_reason text;
alter table purchases add column if not exists voided_at timestamptz;
alter table purchases add column if not exists voided_reason text;

create index if not exists sales_voided_idx on sales (tenant_id, voided_at);
create index if not exists purchases_voided_idx on purchases (tenant_id, voided_at);

-- An installment can be cancelled too, so the row stays and the books keep the
-- record of what was expected and then called off.
alter table installments drop constraint if exists installments_status_check;
alter table installments
    add constraint installments_status_check check (status in ('unpaid', 'paid', 'cancelled'));
