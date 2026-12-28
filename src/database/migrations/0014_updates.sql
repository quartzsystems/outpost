-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Updates of devices' operating systems: what applies to a device, what it
-- needs and has, exclusions, and what was installed (the RMM component).

-- What came of installing updates has a queue of its own on the device.
alter table rmm_device_queues drop constraint rmm_device_queues_queue_check;
alter table rmm_device_queues add constraint rmm_device_queues_queue_check
    check (queue in (1, 2, 3, 4));

alter table rmm_device_patching
    -- What applies to the device, as it was last worked out: its update
    -- policy, that policy's patching::Settings, and the KB numbers not to
    -- install. A change of any takes another version.
    add column policy_id            uuid null references rmm_policies (id),
    add column settings             jsonb null,
    add column excluded             integer[] not null default '{}',
    add column version              bigint not null default 0,
    -- The rest is what the device said last. Whether Outpost can work with
    -- its system's updates; null until it said.
    add column available            boolean null,
    add column applied_version      bigint null,
    -- Outpost has taken over the system's own updating, or gave it back then.
    add column automation           boolean not null default false,
    add column restored_at          timestamptz null,
    -- Settings that something else holds, such as a domain.
    add column held                 text[] not null default '{}',
    add column settings_problem     text not null default '',
    add column assessed_at          timestamptz null,
    add column assessment_failed_at timestamptz null,
    add column error_code           integer null,
    add column error                text not null default '',
    add column next_assessment_at   timestamptz null,
    add column next_download_at     timestamptz null,
    add column next_install_at      timestamptz null,
    add column next_feature_install_at timestamptz null,
    add column next_restart_at      timestamptz null,
    -- Of the stored list of updates.
    add column report_sha256        bytea null check (octet_length(report_sha256) = 32);

-- One row per distinct update across the instance.
create table rmm_updates (
    id             uuid primary key,
    -- What its maker calls it.
    update_id      uuid not null,
    revision       integer not null,
    kb             integer null check (kb > 0),
    title          text not null,
    classification text not null check (classification in (
        'security_updates', 'critical_updates', 'updates', 'drivers', 'feature_packs',
        'update_rollups', 'tools', 'feature_updates')),
    -- Empty if its maker gave none.
    severity       text not null default '',
    released_at    timestamptz null,
    size_bytes     bigint not null default 0,
    needs_restart  boolean not null default false,
    support_url    text not null default '',
    created_at     timestamptz not null default now(),
    unique (update_id, revision)
);

create index rmm_updates_kb_idx on rmm_updates (kb);

-- An update a device needs or has, by its last report.
create table rmm_device_updates (
    device_id     uuid not null references rmm_devices (id),
    update_id     uuid not null references rmm_updates (id),
    -- patching::State: what the system says.
    state         text not null check (state in ('needed', 'restart_needed', 'installed')),
    -- When a span to install it in had passed without that.
    missing_since timestamptz null,
    -- patching::Status, by the policy and the exclusions; null when it is not
    -- even listed.
    status        text null check (status in (
        'installed', 'pending', 'missing', 'not_deployed', 'excluded')),
    status_since  timestamptz not null default now(),
    -- How it came to be installed, if Outpost did it.
    installed_by  text null check (installed_by in ('policy', 'manual')),
    installer_id  uuid null references users (id),
    -- Why the last try failed; null if none did.
    failed_at     timestamptz null,
    error_code    integer null,
    error         text not null default '',
    primary key (device_id, update_id)
);

create index rmm_device_updates_update_idx on rmm_device_updates (update_id, status);
create index rmm_device_updates_open_idx on rmm_device_updates (status_since desc)
    where status in ('pending', 'missing');

-- How many devices of a company (null: of all) have an update in a status,
-- and how many updates of a kind a device has in one. Kept by the triggers below, for the
-- pages that would otherwise count a million rows. Whoever writes
-- rmm_device_updates holds a lock, see db::updates::lock.
create table rmm_update_totals (
    update_id  uuid not null references rmm_updates (id),
    company_id uuid null references companies (id),
    status     text not null,
    devices    bigint not null,
    unique nulls not distinct (company_id, update_id, status)
);

create table rmm_device_update_counts (
    device_id      uuid not null references rmm_devices (id),
    classification text not null,
    severity       text not null,
    status         text not null,
    updates        bigint not null,
    primary key (device_id, classification, severity, status)
);

-- Adds up what a statement changed.
create function rmm_note_updates(devices uuid[], updates uuid[], statuses text[], signs integer[])
    returns void language sql as $$
    with changed as (
        select * from unnest(devices, updates, statuses, signs) as c (device_id, update_id, status, n)
    ), totals as (
        insert into rmm_update_totals (update_id, company_id, status, devices)
        select c.update_id, d.company_id, c.status, sum(c.n)
        from changed c join rmm_devices d on d.id = c.device_id
        group by grouping sets ((1, 2, 3), (1, 3)) having sum(c.n) <> 0
        on conflict (company_id, update_id, status) do update
            set devices = rmm_update_totals.devices + excluded.devices
        returning 1
    )
    insert into rmm_device_update_counts (device_id, classification, severity, status, updates)
    select c.device_id, u.classification, u.severity, c.status, sum(c.n)
    from changed c join rmm_updates u on u.id = c.update_id
    group by 1, 2, 3, 4 having sum(c.n) <> 0
    on conflict (device_id, classification, severity, status) do update
        set updates = rmm_device_update_counts.updates + excluded.updates
$$;

create function rmm_updates_added() returns trigger language plpgsql as $$
begin
    perform rmm_note_updates(array_agg(device_id), array_agg(update_id), array_agg(status),
                             array_agg(1))
    from new_rows where status is not null having count(*) > 0;
    return null;
end $$;

create function rmm_updates_removed() returns trigger language plpgsql as $$
begin
    perform rmm_note_updates(array_agg(device_id), array_agg(update_id), array_agg(status),
                             array_agg(-1))
    from old_rows where status is not null having count(*) > 0;
    return null;
end $$;

create function rmm_updates_changed() returns trigger language plpgsql as $$
begin
    perform rmm_note_updates(array_agg(device_id), array_agg(update_id), array_agg(status),
                             array_agg(n))
    from (select n.device_id, n.update_id, s.status, s.n
          from new_rows n
          join old_rows o on o.device_id = n.device_id and o.update_id = n.update_id
          cross join lateral (values (n.status, 1), (o.status, -1)) as s (status, n)
          where n.status is distinct from o.status and s.status is not null) c
    having count(*) > 0;
    return null;
end $$;

create trigger rmm_device_updates_added after insert on rmm_device_updates
    referencing new table as new_rows
    for each statement execute function rmm_updates_added();
create trigger rmm_device_updates_removed after delete on rmm_device_updates
    referencing old table as old_rows
    for each statement execute function rmm_updates_removed();
create trigger rmm_device_updates_changed after update on rmm_device_updates
    referencing old table as old_rows new table as new_rows
    for each statement execute function rmm_updates_changed();

-- patching::status, which a test compares it with. `mode` is what the policy
-- has for the update's classification; null without a policy.
create function rmm_update_status(mode text, state text, is_excluded boolean, missed boolean)
    returns text language sql immutable parallel safe as $$
    select case
        when mode = 'do_not_deploy' then null
        when state = 'installed' then 'installed'
        when state = 'restart_needed' then 'pending'
        when is_excluded then 'excluded'
        when mode = 'deploy' then case when missed then 'missing' else 'pending' end
        else 'not_deployed'
    end
$$;

-- KB numbers a policy is not to install, and where.
create table rmm_update_exclusions (
    id         uuid primary key,
    short_id   bigint not null default next_short_id('rmm_update_exclusions'),
    name       text not null check (length(btrim(name)) between 1 and 100),
    note       text not null default '',
    kbs        integer[] not null check (cardinality(kbs) between 1 and 500),
    -- On every device; then it has no targets.
    everywhere boolean not null default false,
    created_by uuid not null references users (id),
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
);

create unique index rmm_update_exclusions_short_id_key on rmm_update_exclusions (short_id);

create trigger rmm_update_exclusions_set_updated_at before update on rmm_update_exclusions
    for each row execute function set_updated_at();

create table rmm_update_exclusion_targets (
    exclusion_id uuid not null references rmm_update_exclusions (id) on delete cascade,
    company_id   uuid null references companies (id),
    site_id      uuid null references company_sites (id),
    group_id     uuid null references rmm_groups (id),
    device_id    uuid null references rmm_devices (id),
    check (num_nonnulls(company_id, site_id, group_id, device_id) = 1),
    unique nulls not distinct (exclusion_id, company_id, site_id, group_id, device_id)
);

create index rmm_update_exclusion_targets_company_idx on rmm_update_exclusion_targets (company_id);
create index rmm_update_exclusion_targets_site_idx on rmm_update_exclusion_targets (site_id);
create index rmm_update_exclusion_targets_group_idx on rmm_update_exclusion_targets (group_id);
create index rmm_update_exclusion_targets_device_idx on rmm_update_exclusion_targets (device_id);

-- Which exclusions apply to which devices; one may do so in several ways.
create view rmm_device_exclusions as
select d.id as device_id, x.id as exclusion_id
from rmm_devices d join rmm_update_exclusions x on x.everywhere
union all
select d.id, t.exclusion_id
from rmm_devices d join rmm_update_exclusion_targets t on t.company_id = d.company_id
union all
select d.id, t.exclusion_id
from rmm_devices d join rmm_update_exclusion_targets t on t.site_id = d.site_id
union all
select m.device_id, t.exclusion_id
from rmm_group_members m join rmm_update_exclusion_targets t on t.group_id = m.group_id
union all
select t.device_id, t.exclusion_id
from rmm_update_exclusion_targets t where t.device_id is not null;

-- Devices to which another update policy or other exclusions may apply now,
-- written by the triggers below in the transaction that changed it.
-- rmm::updates takes them.
create table rmm_update_work (
    id        bigint generated always as identity primary key,
    device_id uuid not null
);

create function rmm_update_work_device() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id) values (new.id);
    return null;
end $$;

create function rmm_update_work_site() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id)
    select id from rmm_devices
    where site_id = coalesce(new.site_id, old.site_id) and archived_at is null;
    return null;
end $$;

create function rmm_update_work_all() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id)
    select id from rmm_devices where archived_at is null;
    return null;
end $$;

create function rmm_update_work_policy() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id)
    select device_id from rmm_device_policies where update_policy_id = new.id;
    return null;
end $$;

create function rmm_update_work_member() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id)
    select coalesce(new.device_id, old.device_id)
    where exists (select 1 from rmm_update_exclusion_targets
                  where group_id = coalesce(new.group_id, old.group_id));
    return null;
end $$;

create function rmm_update_work_exclusion() returns trigger language plpgsql as $$
begin
    insert into rmm_update_work (device_id)
    select distinct device_id from rmm_device_exclusions where exclusion_id = new.id;
    return null;
end $$;

create function rmm_update_work_target() returns trigger language plpgsql as $$
declare
    t rmm_update_exclusion_targets := coalesce(new, old);
begin
    insert into rmm_update_work (device_id)
    select d.id from rmm_devices d
    where d.archived_at is null
      and case when t.company_id is not null then d.company_id = t.company_id
               when t.site_id is not null then d.site_id = t.site_id
               when t.device_id is not null then d.id = t.device_id
               else d.id in (select m.device_id from rmm_group_members m
                             where m.group_id = t.group_id) end;
    return null;
end $$;

create trigger rmm_devices_update_work_new after insert on rmm_devices
    for each row execute function rmm_update_work_device();
create trigger rmm_devices_update_work after update on rmm_devices
    for each row when ((old.site_id, old.device_type, old.archived_at)
                       is distinct from (new.site_id, new.device_type, new.archived_at))
    execute function rmm_update_work_device();
create trigger rmm_site_packages_update_work after insert or update or delete
    on rmm_site_packages
    for each row execute function rmm_update_work_site();
create trigger rmm_packages_update_work after update of desktop_policy_id, server_policy_id,
    is_default on rmm_packages
    for each row when (
        (old.desktop_policy_id, old.server_policy_id, old.is_default)
        is distinct from (new.desktop_policy_id, new.server_policy_id, new.is_default))
    execute function rmm_update_work_all();
create trigger rmm_policies_update_work after update of settings on rmm_policies
    for each row when (new.kind <> 'endpoint' and old.settings is distinct from new.settings)
    execute function rmm_update_work_policy();
create trigger rmm_group_members_update_work after insert or delete on rmm_group_members
    for each row execute function rmm_update_work_member();
create trigger rmm_update_exclusions_work after update of kbs on rmm_update_exclusions
    for each row execute function rmm_update_work_exclusion();
create trigger rmm_update_exclusions_work_new after insert on rmm_update_exclusions
    for each row when (new.everywhere) execute function rmm_update_work_all();
create trigger rmm_update_exclusions_work_moved after update of everywhere
    on rmm_update_exclusions
    for each row when (old.everywhere <> new.everywhere) execute function rmm_update_work_all();
create trigger rmm_update_exclusions_work_gone after delete on rmm_update_exclusions
    for each row when (old.everywhere) execute function rmm_update_work_all();
create trigger rmm_update_exclusion_targets_work after insert or delete
    on rmm_update_exclusion_targets
    for each row execute function rmm_update_work_target();

-- What was installed, or was not. Kept for a year.
create table rmm_update_installs (
    -- Made by the device, before it began.
    id             uuid primary key,
    device_id      uuid not null references rmm_devices (id),
    -- Where the device was then.
    company_id     uuid not null references companies (id),
    site_id        uuid not null references company_sites (id),
    update_id      uuid not null references rmm_updates (id),
    installed_by   text not null check (installed_by in ('policy', 'manual')),
    -- Who, if it was a person.
    user_id        uuid null references users (id),
    -- What asked for it.
    run_id         uuid null references rmm_job_runs (id),
    started_at     timestamptz not null,
    finished_at    timestamptz not null,
    result         text not null check (result in ('succeeded', 'failed')),
    -- The system's own, and what it means.
    error_code     integer null,
    error          text not null default '',
    restart_needed boolean not null default false,
    check (installed_by = 'manual' or user_id is null)
);

create index rmm_update_installs_finished_idx on rmm_update_installs (finished_at desc, id desc);
create index rmm_update_installs_device_idx
    on rmm_update_installs (device_id, finished_at desc, id desc);

-- Jobs also assess, install updates and restart; those have no task.
alter table rmm_jobs
    add column kind text not null default 'task' check (kind in (
        'task', 'assess', 'install_all', 'install', 'restart')),
    -- [{"id", "revision"}] of 'install'.
    add column updates jsonb not null default '[]',
    -- Of 'restart'.
    add column delay_seconds integer not null default 0 check (delay_seconds between 0 and 3600),
    alter column task_id drop not null,
    alter column version_id drop not null,
    add check ((kind = 'task') = (task_id is not null)),
    add check ((kind = 'task') = (version_id is not null));

-- Devices from before this migration.
insert into rmm_update_work (device_id) select id from rmm_devices where archived_at is null;
