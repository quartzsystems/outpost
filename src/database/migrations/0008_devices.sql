-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Devices and the tokens they enroll with (the RMM component).

-- Lets a row that names a company and a site be sure the site is the
-- company's own.
alter table company_sites add constraint company_sites_id_company_id_key unique (id, company_id);

-- A token lets devices enroll into one site. The token itself is shown once
-- and never stored: only its SHA-256.
create table rmm_enrollment_tokens (
    id          uuid primary key,
    company_id  uuid not null references companies (id),
    site_id     uuid not null,
    name        text not null check (length(btrim(name)) between 1 and 100),
    token_hash  bytea not null check (octet_length(token_hash) = 32),
    expires_at  timestamptz not null,
    -- Null: any number of uses.
    max_uses    integer null check (max_uses > 0),
    uses        integer not null default 0 check (uses >= 0),
    created_by  uuid null references users (id),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    revoked_at  timestamptz null,
    foreign key (site_id, company_id) references company_sites (id, company_id)
);

create unique index rmm_enrollment_tokens_token_hash_key on rmm_enrollment_tokens (token_hash);
create index rmm_enrollment_tokens_company_id_idx on rmm_enrollment_tokens (company_id);
create index rmm_enrollment_tokens_site_id_idx on rmm_enrollment_tokens (site_id);

create trigger rmm_enrollment_tokens_set_updated_at before update on rmm_enrollment_tokens
    for each row execute function set_updated_at();

create table rmm_devices (
    id                  uuid primary key,
    short_id            bigint not null default next_short_id('rmm_devices'),
    company_id          uuid not null references companies (id),
    site_id             uuid not null,
    -- The host name, as the agent reports it.
    name                text not null check (length(name) between 1 and 255),
    -- What people call it here. Starts as the host name.
    friendly_name       text not null check (length(btrim(friendly_name)) between 1 and 100),
    -- SHA-256 of the operating system's own identifier.
    machine_id_hash     bytea not null check (octet_length(machine_id_hash) = 32),
    -- Ed25519. The private half never leaves the device.
    public_key          bytea not null check (octet_length(public_key) = 32),
    -- The host name the device reaches this instance by: a handshake signed
    -- for another one is refused.
    server_host         text not null check (length(server_host) between 1 and 300),
    os_family           text not null check (os_family in ('windows', 'macos', 'linux')),
    os_name             text not null default '',
    os_version          text not null default '',
    arch                text not null default '',
    device_type         text not null check (device_type in ('desktop', 'server')),
    is_virtual          boolean not null default false,
    last_user           text null,
    last_restart_at     timestamptz null,
    -- One set per agent: outpost-agent (rmm) and outpost-remote-agent (remote).
    -- Whether an agent is online is kept in memory, never here.
    rmm_version         text null,
    rmm_first_seen_at   timestamptz null,
    rmm_last_seen_at    timestamptz null,
    remote_version      text null,
    remote_first_seen_at timestamptz null,
    remote_last_seen_at timestamptz null,
    last_ip             inet null,
    enrollment_token_id uuid null references rmm_enrollment_tokens (id),
    created_at          timestamptz not null default now(),
    updated_at          timestamptz not null default now(),
    -- Archived is revoked: its agents are refused from then on.
    archived_at         timestamptz null,
    foreign key (site_id, company_id) references company_sites (id, company_id)
);

create unique index rmm_devices_short_id_key on rmm_devices (short_id);
create unique index rmm_devices_machine_key on rmm_devices (company_id, machine_id_hash)
    where archived_at is null;
-- Archived devices included: their keys stay refused.
create unique index rmm_devices_public_key_key on rmm_devices (public_key);
create index rmm_devices_company_id_idx on rmm_devices (company_id);
create index rmm_devices_site_id_idx on rmm_devices (site_id);
create index rmm_devices_friendly_name_idx on rmm_devices (lower(friendly_name));

-- Not on the columns that say when an agent was seen: those change every
-- minute and are no edit of the device.
create trigger rmm_devices_set_updated_at
    before update of site_id, name, friendly_name, public_key, os_family, os_name, os_version,
        arch, device_type, is_virtual, last_user, last_restart_at, rmm_version, remote_version,
        archived_at
    on rmm_devices
    for each row execute function set_updated_at();
