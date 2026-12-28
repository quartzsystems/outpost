-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Data keys for secrets that belong to no organization, one per purpose (for
-- example 'auth' for users' TOTP secrets). Each is wrapped by the master key with
-- 'outpost:instance-key:<purpose>' as associated data, so the table alone opens
-- nothing.
create table instance_keys (
    purpose     text primary key,
    wrapped_key bytea not null,
    created_at  timestamptz not null default now()
);

-- Instance settings, one JSON document per key. A missing row means the
-- defaults the server knows. Keys: 'security' (MFA requirement, password policy,
-- idle timeout), 'branding' (accent color, corners, site URL), 'email' (SMTP
-- server) and 'organization_sidebar' (the default sidebar layout).
create table settings (
    key        text primary key,
    value      jsonb not null,
    updated_at timestamptz not null default now()
);

create trigger settings_set_updated_at before update on settings
    for each row execute function set_updated_at();

-- The instance's own logo, shown in place of the Outpost one: at most one
-- row. Same rules as organization logos: raster formats only, never SVG.
create table instance_logo (
    singleton    boolean primary key default true check (singleton),
    content_type text not null
        check (content_type in ('image/png', 'image/jpeg', 'image/webp')),
    data         bytea not null check (octet_length(data) between 1 and 524288),
    updated_at   timestamptz not null default now()
);
