-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- The keys this instance signs with what devices are to do (the RMM component).

create table rmm_command_keys (
    id          uuid primary key,
    -- Ed25519.
    public_key  bytea not null check (octet_length(public_key) = 32),
    -- The private half, sealed with the 'commands' instance key and the id as
    -- associated data.
    sealed      bytea not null,
    created_at  timestamptz not null default now(),
    -- Set when another took its place. It is kept while a device still trusts
    -- it: only its signature makes such a device trust the new one.
    retired_at  timestamptz null
);

create unique index rmm_command_keys_public_key_key on rmm_command_keys (public_key);
create unique index rmm_command_keys_current_key on rmm_command_keys ((true))
    where retired_at is null;

-- The command key a device says it trusts; null until it has said.
alter table rmm_devices add column command_key bytea null
    check (octet_length(command_key) = 32);
