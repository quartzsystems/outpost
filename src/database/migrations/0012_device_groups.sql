-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Groups of devices (the RMM component). Not to be confused with groups,
-- which are of users.
create table rmm_groups (
    id          uuid primary key,
    short_id    bigint not null default next_short_id('rmm_groups'),
    name        text not null check (length(btrim(name)) between 1 and 100),
    description text not null default '',
    -- What it can hold: one of these at most; none for every device.
    company_id  uuid null references companies (id),
    site_id     uuid null references company_sites (id),
    -- model::Rules; null for a static group, whose members people choose.
    rules       jsonb null,
    created_by  uuid not null references users (id),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    archived_at timestamptz null,
    check (num_nonnulls(company_id, site_id) <= 1)
);

create unique index rmm_groups_short_id_key on rmm_groups (short_id);

create trigger rmm_groups_set_updated_at before update on rmm_groups
    for each row execute function set_updated_at();

-- Who is in which group: chosen by a person, or by the rules.
create table rmm_group_members (
    group_id  uuid not null references rmm_groups (id),
    device_id uuid not null references rmm_devices (id),
    added_at  timestamptz not null default now(),
    primary key (group_id, device_id)
);

create index rmm_group_members_device_id_idx on rmm_group_members (device_id);

-- Devices that changed in a way rules may look at, written by the triggers
-- below in the transaction that changed them. rmm::groups takes them.
create table rmm_group_work (
    id        bigint generated always as identity primary key,
    device_id uuid not null
);

create function rmm_group_work_device() returns trigger language plpgsql as $$
begin
    insert into rmm_group_work (device_id) values (new.id);
    return null;
end $$;

create function rmm_group_work_part() returns trigger language plpgsql as $$
begin
    insert into rmm_group_work (device_id) values (new.device_id);
    return null;
end $$;

create function rmm_group_work_site() returns trigger language plpgsql as $$
begin
    insert into rmm_group_work (device_id)
    select id from rmm_devices
    where site_id = coalesce(new.site_id, old.site_id) and archived_at is null;
    return null;
end $$;

create function rmm_group_work_all() returns trigger language plpgsql as $$
begin
    insert into rmm_group_work (device_id)
    select id from rmm_devices where archived_at is null;
    return null;
end $$;

create trigger rmm_devices_group_work_new after insert on rmm_devices
    for each row execute function rmm_group_work_device();
-- Of when it was seen only a jump counts: the rest is a matter of days.
create trigger rmm_devices_group_work after update on rmm_devices
    for each row when (
        (old.site_id, old.name, old.friendly_name, old.os_family, old.os_name, old.os_version,
         old.arch, old.device_type, old.is_virtual, old.last_user, old.rmm_version,
         old.archived_at)
        is distinct from
        (new.site_id, new.name, new.friendly_name, new.os_family, new.os_name, new.os_version,
         new.arch, new.device_type, new.is_virtual, new.last_user, new.rmm_version,
         new.archived_at)
        or old.rmm_last_seen_at is null and new.rmm_last_seen_at is not null
        or new.rmm_last_seen_at - old.rmm_last_seen_at > interval '12 hours')
    execute function rmm_group_work_device();
create trigger rmm_device_hardware_group_work after insert or update of sha256
    on rmm_device_hardware
    for each row execute function rmm_group_work_part();
create trigger rmm_device_patching_group_work after insert or
    update of installed, pending, missing, restart_pending_since on rmm_device_patching
    for each row execute function rmm_group_work_part();
create trigger rmm_site_packages_group_work after insert or update or delete
    on rmm_site_packages
    for each row execute function rmm_group_work_site();
create trigger rmm_packages_group_work after update of desktop_policy_id, server_policy_id,
    is_default on rmm_packages
    for each row when (
        (old.desktop_policy_id, old.server_policy_id, old.is_default)
        is distinct from (new.desktop_policy_id, new.server_policy_id, new.is_default))
    execute function rmm_group_work_all();

-- The numbers in a version, so that 10 comes after 9 and 1.0 is 1.
create function version_numbers(version text) returns numeric[]
    language sql immutable parallel safe as $$
    select coalesce(array_agg(n order by at) filter (where at <= last), '{}')
    from (select m[1]::numeric as n, at, max(at) filter (where m[1]::numeric <> 0) over () as last
          from regexp_matches(left(version, 200), '\d+', 'g') with ordinality as t (m, at)) numbers
$$;
