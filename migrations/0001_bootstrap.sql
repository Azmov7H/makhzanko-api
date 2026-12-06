-- Bootstrap schema.
--
-- Proves the migration pipeline works end to end and gives later increments a
-- place to record schema-level facts that are not code (for example which
-- dataset a database holds).

create table if not exists app_meta (
    key        text primary key,
    value      text not null,
    updated_at timestamptz not null default now()
);

insert into app_meta (key, value)
values ('schema', 'bootstrap')
on conflict (key) do update
    set value = excluded.value,
        updated_at = now();
