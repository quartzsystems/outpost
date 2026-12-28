-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Which companies a user without all_companies works in: the ones
-- given to them here, and the ones given to their groups.
create table user_companies (
    user_id         uuid not null references users (id) on delete cascade,
    company_id uuid not null references companies (id) on delete cascade,
    primary key (user_id, company_id)
);

create index user_companies_company_idx on user_companies (company_id);

create table groups (
    id                     uuid primary key,
    short_id               bigint not null default next_short_id('groups'),
    name                   text not null check (length(btrim(name)) between 1 and 100),
    description            text not null default '' check (length(description) <= 500),
    -- New companies are added to the group as they are created.
    auto_add_companies boolean not null default false,
    created_at             timestamptz not null default now(),
    updated_at             timestamptz not null default now()
);

create unique index groups_short_id_key on groups (short_id);
create unique index groups_name_key on groups (lower(name));

create trigger groups_set_updated_at before update on groups
    for each row execute function set_updated_at();

create table group_members (
    group_id uuid not null references groups (id) on delete cascade,
    user_id  uuid not null references users (id) on delete cascade,
    primary key (group_id, user_id)
);

create index group_members_user_idx on group_members (user_id);

create table group_companies (
    group_id        uuid not null references groups (id) on delete cascade,
    company_id uuid not null references companies (id) on delete cascade,
    primary key (group_id, company_id)
);

create index group_companies_company_idx on group_companies (company_id);
