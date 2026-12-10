-- A cancellation posts its own entry, so the journal keeps the sale and its
-- reversal side by side instead of overwriting the original.
alter table journal_entries drop constraint if exists journal_entries_source_check;
alter table journal_entries
    add constraint journal_entries_source_check
    check (source in ('manual', 'sale', 'purchase', 'expense', 'treasury', 'sale_void', 'purchase_void'));
