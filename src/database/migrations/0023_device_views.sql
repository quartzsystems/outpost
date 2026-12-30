-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- The views of the tables of devices that people made for themselves.

create table rmm_device_views (
    id              uuid primary key,
    user_id         uuid not null references users (id) on delete cascade,
    name            text not null check (name <> ''),
    description     text not null,
    opens_first     boolean not null,
    density         text not null check (density in ('compact', 'normal', 'comfortable')),
    rows_per_page   integer not null check (rows_per_page in (25, 50, 100)),
    -- Names of columns, as model::DeviceColumn has them.
    sort            text not null,
    descending      boolean not null,
    -- 0: only when something changes.
    refresh_seconds integer not null check (refresh_seconds in (0, 30, 60, 300)),
    columns         text[] not null,
    conditions      jsonb not null,
    -- Set while it is a tab; the tabs are in this order.
    starred_at      timestamptz null,
    created_at      timestamptz not null default now(),
    updated_at      timestamptz not null default now()
);

create index rmm_device_views_user_id_idx on rmm_device_views (user_id);
create unique index rmm_device_views_opens_first_key on rmm_device_views (user_id)
    where opens_first;
