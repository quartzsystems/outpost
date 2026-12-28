-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Organization types and statuses: short lists every organization picks from.
-- A few common ones to start with; anyone who can create organizations adds
-- more. An archived one is no longer offered, but organizations that have it
-- keep it; names need only be unique among the ones still offered.
create table organization_types (
    id          uuid primary key,
    name        text not null check (length(btrim(name)) between 1 and 50),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create unique index organization_types_name_key on organization_types (lower(name))
    where archived_at is null;

create trigger organization_types_set_updated_at before update on organization_types
    for each row execute function set_updated_at();

create table organization_statuses (
    id          uuid primary key,
    name        text not null check (length(btrim(name)) between 1 and 50),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create unique index organization_statuses_name_key on organization_statuses (lower(name))
    where archived_at is null;

create trigger organization_statuses_set_updated_at before update on organization_statuses
    for each row execute function set_updated_at();

insert into organization_types (id, name) values
    (gen_random_uuid(), 'Client'),
    (gen_random_uuid(), 'Prospect'),
    (gen_random_uuid(), 'Vendor'),
    (gen_random_uuid(), 'Partner'),
    (gen_random_uuid(), 'Internal');
insert into organization_statuses (id, name) values
    (gen_random_uuid(), 'Active'),
    (gen_random_uuid(), 'Inactive');

-- Client organizations: the tenants. Every tenant-owned table references this
-- table through `organization_id uuid not null` with an index.
create table organizations (
    id          uuid primary key,
    short_id    bigint not null default next_short_id('organizations'),
    name        text not null check (length(btrim(name)) between 1 and 200),
    short_name  text null check (short_name is null or length(btrim(short_name)) between 1 and 32),
    type_id     uuid null references organization_types (id) on delete set null,
    status_id   uuid null references organization_statuses (id) on delete set null,
    description text not null default '' check (length(description) <= 2000),
    -- What everyone working for the organization should know first, in Markdown.
    quick_notes text not null default '' check (length(quick_notes) <= 20000),
    -- The sidebar's headers and the pages under each, when the organization has
    -- a layout of its own. Null means the instance's default: the settings row
    -- 'organization_sidebar', or the server's built-in one without it.
    sidebar     jsonb null,
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create index organizations_name_idx on organizations (lower(name));
create unique index organizations_short_id_key on organizations (short_id);
create index organizations_type_id_idx on organizations (type_id);
create index organizations_status_id_idx on organizations (status_id);

create trigger organizations_set_updated_at before update on organizations
    for each row execute function set_updated_at();

-- An organization's logo: at most one, kept out of organizations so that
-- reading an organization never reads the image. Same rules as profile
-- pictures: raster formats only, never SVG.
create table organization_logos (
    organization_id uuid primary key references organizations (id) on delete cascade,
    content_type    text not null
        check (content_type in ('image/png', 'image/jpeg', 'image/webp')),
    data            bytea not null check (octet_length(data) between 1 and 524288),
    updated_at      timestamptz not null default now()
);

-- An organization's sites. One of them is the primary location.
create table organization_locations (
    id              uuid primary key,
    organization_id uuid not null references organizations (id) on delete cascade,
    name            text not null check (length(btrim(name)) between 1 and 100),
    address_1       text not null check (length(btrim(address_1)) between 1 and 200),
    address_2       text not null default '' check (length(address_2) <= 200),
    city            text not null default '' check (length(city) <= 100),
    region          text not null default '' check (length(region) <= 100),
    postal_code     text not null default '' check (length(postal_code) <= 20),
    country         text null check (country ~ '^[A-Z]{2}$'),
    is_primary      boolean not null default false,
    created_at      timestamptz not null default now(),
    updated_at      timestamptz not null default now(),
    archived_at     timestamptz null
);

create index organization_locations_organization_id_idx on organization_locations (organization_id);
create unique index organization_locations_primary_key on organization_locations (organization_id)
    where is_primary and archived_at is null;

create trigger organization_locations_set_updated_at before update on organization_locations
    for each row execute function set_updated_at();

-- Each user's favorite organizations, and the ones they opened last.
create table organization_favorites (
    user_id         uuid not null references users (id) on delete cascade,
    organization_id uuid not null references organizations (id) on delete cascade,
    created_at      timestamptz not null default now(),
    primary key (user_id, organization_id)
);

create index organization_favorites_organization_id_idx on organization_favorites (organization_id);

create table organization_visits (
    user_id         uuid not null references users (id) on delete cascade,
    organization_id uuid not null references organizations (id) on delete cascade,
    visited_at      timestamptz not null default now(),
    primary key (user_id, organization_id)
);

create index organization_visits_recent_idx on organization_visits (user_id, visited_at desc);
create index organization_visits_organization_id_idx on organization_visits (organization_id);
