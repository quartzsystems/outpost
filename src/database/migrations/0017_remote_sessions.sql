-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Remote desktop sessions (the remote desktop component).

-- Signs what either component has a device do, so it belongs to neither.
alter table rmm_command_keys rename to command_keys;
alter index rmm_command_keys_pkey rename to command_keys_pkey;
alter index rmm_command_keys_public_key_key rename to command_keys_public_key_key;
alter index rmm_command_keys_current_key rename to command_keys_current_key;

create table remote_sessions (
    id              uuid primary key,
    short_id        bigint not null default next_short_id('remote_sessions'),
    device_id       uuid not null references rmm_devices (id),
    company_id      uuid not null references companies (id),
    user_id         uuid not null references users (id),
    -- The address the user asked for it from.
    ip              inet null,
    created_at      timestamptz not null default now(),
    -- When the viewer and the device were first joined.
    started_at      timestamptz null,
    ended_at        timestamptz null,
    end_reason      text null,
    bytes_to_viewer bigint not null default 0,
    bytes_to_device bigint not null default 0,
    -- How the two reach each other.
    path            text not null default 'relay' check (path in ('relay')),
    -- As the device says; empty until it does.
    encoder         text not null default '',
    capture         text not null default '',
    check ((ended_at is null) = (end_reason is null))
);

create index remote_sessions_device_idx on remote_sessions (device_id, created_at desc);
create index remote_sessions_user_idx on remote_sessions (user_id);
-- One session per device at a time.
create unique index remote_sessions_open_key on remote_sessions (device_id)
    where ended_at is null;
