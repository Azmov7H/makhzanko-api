-- A return posts its own entry, the same way a cancellation does: the journal
-- keeps the sale, the reversal and the return side by side instead of folding
-- them into one number.
alter table journal_entries drop constraint if exists journal_entries_source_check;
alter table journal_entries
    add constraint journal_entries_source_check
    check (source in (
        'manual',
        'sale',
        'purchase',
        'expense',
        'treasury',
        'sale_void',
        'purchase_void',
        'sale_return'
    ));
