-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Built-in roles (admin, manager, technician, read_only) live in code; a user
-- with a custom role has role 'custom' and custom_role_id set.
create table roles (
    id          uuid primary key,
    short_id    bigint not null default next_short_id('roles'),
    name        text not null check (length(btrim(name)) between 1 and 100),
    description text not null default '' check (length(description) <= 500),
    permissions text[] not null default '{}',
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now()
);

create unique index roles_short_id_key on roles (short_id);
create unique index roles_name_key on roles (lower(name));

create trigger roles_set_updated_at before update on roles
    for each row execute function set_updated_at();

-- Instance-wide user accounts. Users are not tenant-owned: they work in every
-- organization (all_organizations) or in the ones given to them directly and
-- to their groups. Administrators always work in all.
--
-- A user's full name is first and last name joined by a space, never stored.
-- A deleted user is archived, not removed, so the audit log keeps naming who
-- did what; their e-mail address is free again.
--
-- A password someone else set (at creation, by an administrator or on the
-- command line) is temporary: the user must replace it before doing anything
-- else, and it stops working after password_expires_at.
create table users (
    id                       uuid primary key,
    short_id                 bigint not null default next_short_id('users'),
    email                    text not null check (email = lower(btrim(email)) and email like '%_@_%'),
    first_name               text not null
        check (first_name = btrim(first_name) and length(first_name) > 0),
    last_name                text not null check (last_name = btrim(last_name)),
    password_hash            text not null,
    password_changed_at      timestamptz not null default now(),
    password_change_required boolean not null default false,
    password_expires_at      timestamptz null,
    role                     text not null
        check (role in ('admin', 'manager', 'technician', 'read_only', 'custom')),
    custom_role_id           uuid null references roles (id),
    all_organizations        boolean not null default true,
    -- An administrator requires two-factor authentication of this user,
    -- whatever the instance setting says. Whether it is on is in user_totp.
    mfa_required             boolean not null default false,
    last_login_at            timestamptz null,
    created_at               timestamptz not null default now(),
    updated_at               timestamptz not null default now(),
    archived_at              timestamptz null,
    constraint users_custom_role_check
        check ((role = 'custom') = (custom_role_id is not null))
);

create unique index users_email_key on users (email) where archived_at is null;
create unique index users_short_id_key on users (short_id);
create index users_custom_role_idx on users (custom_role_id) where custom_role_id is not null;

create trigger users_set_updated_at before update on users
    for each row execute function set_updated_at();

-- A user's profile picture: at most one, kept in the database with everything
-- else so a database backup is complete. A user without a row gets the default
-- picture. Kept out of users so that reading a user never reads the image.
-- Only raster formats a browser shows in an <img>; never SVG, which can carry
-- script.
create table user_avatars (
    user_id      uuid primary key references users (id) on delete cascade,
    content_type text not null
        check (content_type in ('image/png', 'image/jpeg', 'image/webp')),
    data         bytea not null check (octet_length(data) between 1 and 524288),
    updated_at   timestamptz not null default now()
);
