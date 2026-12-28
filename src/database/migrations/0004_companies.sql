-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Company types and statuses: short lists every company picks from.
-- A few common ones to start with; anyone who can create companies adds
-- more. An archived one is no longer offered, but companies that have it
-- keep it; names need only be unique among the ones still offered.
create table company_types (
    id          uuid primary key,
    name        text not null check (length(btrim(name)) between 1 and 50),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create unique index company_types_name_key on company_types (lower(name))
    where archived_at is null;

create trigger company_types_set_updated_at before update on company_types
    for each row execute function set_updated_at();

create table company_statuses (
    id          uuid primary key,
    name        text not null check (length(btrim(name)) between 1 and 50),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create unique index company_statuses_name_key on company_statuses (lower(name))
    where archived_at is null;

create trigger company_statuses_set_updated_at before update on company_statuses
    for each row execute function set_updated_at();

insert into company_types (id, name) values
    (gen_random_uuid(), 'Client'),
    (gen_random_uuid(), 'Prospect'),
    (gen_random_uuid(), 'Vendor'),
    (gen_random_uuid(), 'Partner'),
    (gen_random_uuid(), 'Internal');
insert into company_statuses (id, name) values
    (gen_random_uuid(), 'Active'),
    (gen_random_uuid(), 'Inactive');

-- Client companies: the tenants. Every tenant-owned table references this
-- table through `company_id uuid not null` with an index.
create table companies (
    id          uuid primary key,
    short_id    bigint not null default next_short_id('companies'),
    name        text not null check (length(btrim(name)) between 1 and 200),
    short_name  text null check (short_name is null or length(btrim(short_name)) between 1 and 32),
    type_id     uuid null references company_types (id) on delete set null,
    status_id   uuid null references company_statuses (id) on delete set null,
    description text not null default '' check (length(description) <= 2000),
    -- What everyone working for the company should know first, in Markdown.
    quick_notes text not null default '' check (length(quick_notes) <= 20000),
    -- The sidebar's headers and the pages under each, when the company has
    -- a layout of its own. Null means the instance's default: the settings row
    -- 'company_sidebar', or the server's built-in one without it.
    sidebar     jsonb null,
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null
);

create index companies_name_idx on companies (lower(name));
create unique index companies_short_id_key on companies (short_id);
create index companies_type_id_idx on companies (type_id);
create index companies_status_id_idx on companies (status_id);

create trigger companies_set_updated_at before update on companies
    for each row execute function set_updated_at();

-- A company's logo: at most one, kept out of companies so that
-- reading a company never reads the image. Same rules as profile
-- pictures: raster formats only, never SVG.
create table company_logos (
    company_id uuid primary key references companies (id) on delete cascade,
    content_type    text not null
        check (content_type in ('image/png', 'image/jpeg', 'image/webp')),
    data            bytea not null check (octet_length(data) between 1 and 524288),
    updated_at      timestamptz not null default now()
);

-- A company's sites. One of them is the primary site.
create table company_sites (
    id              uuid primary key,
    company_id uuid not null references companies (id) on delete cascade,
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

create index company_sites_company_id_idx on company_sites (company_id);
create unique index company_sites_primary_key on company_sites (company_id)
    where is_primary and archived_at is null;

create trigger company_sites_set_updated_at before update on company_sites
    for each row execute function set_updated_at();

-- Each user's favorite companies, and the ones they opened last.
create table company_favorites (
    user_id         uuid not null references users (id) on delete cascade,
    company_id uuid not null references companies (id) on delete cascade,
    created_at      timestamptz not null default now(),
    primary key (user_id, company_id)
);

create index company_favorites_company_id_idx on company_favorites (company_id);

create table company_visits (
    user_id         uuid not null references users (id) on delete cascade,
    company_id uuid not null references companies (id) on delete cascade,
    visited_at      timestamptz not null default now(),
    primary key (user_id, company_id)
);

create index company_visits_recent_idx on company_visits (user_id, visited_at desc);
create index company_visits_company_id_idx on company_visits (company_id);
