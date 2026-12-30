-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Orders to remove Outpost from a device.

create table rmm_uninstalls (
    id         uuid primary key,
    device_id  uuid not null references rmm_devices (id),
    state      text not null default 'pending'
               check (state in ('pending', 'started', 'failed', 'cancelled')),
    -- Why it failed.
    reason     text null,
    created_by uuid not null references users (id),
    created_at timestamptz not null default now(),
    ended_at   timestamptz null,
    check ((state = 'pending') = (ended_at is null)),
    check ((state = 'failed') = (reason is not null))
);

-- The one a device has to show, if any: a failed one until somebody has seen
-- it.
create unique index rmm_uninstalls_open_key on rmm_uninstalls (device_id)
    where state in ('pending', 'failed');
create index rmm_uninstalls_created_by_idx on rmm_uninstalls (created_by);

-- Null for a device that somebody archived.
alter table rmm_devices add column archive_reason text null;
