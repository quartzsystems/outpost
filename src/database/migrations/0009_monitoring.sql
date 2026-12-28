-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Policies and their packages, what devices measure and have, and alerts (the
-- RMM component).

-- Every edit of every policy takes the next one, so a version alone says which
-- policy in which state a device runs.
create sequence rmm_policy_version_seq;

create table rmm_policies (
    id          uuid primary key,
    kind        text not null check (kind in ('endpoint', 'desktop_updates', 'server_updates')),
    short_id    bigint not null default next_short_id('rmm_policies'),
    name        text not null check (length(btrim(name)) between 1 and 100),
    description text not null default '' check (length(description) <= 500),
    -- Of an Endpoint policy, model::PolicySettings: the checks, and the
    -- features' switches. Of the others, patching::Settings.
    settings    jsonb not null,
    version     bigint not null default nextval('rmm_policy_version_seq'),
    -- The Endpoint policy of packages that name none.
    is_default  boolean not null default false,
    -- The one every instance has.
    is_built_in boolean not null default false,
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    -- Kept when deleted: alerts name the policy they came from.
    archived_at timestamptz null,
    check (archived_at is null or not (is_default or is_built_in)),
    check (kind = 'endpoint' or not (is_default or is_built_in)),
    check (kind <> 'endpoint' or jsonb_typeof(settings -> 'checks') = 'array'),
    unique (id, kind)
);

create unique index rmm_policies_short_id_key on rmm_policies (short_id);
create unique index rmm_policies_name_key on rmm_policies (kind, lower(name)) where archived_at is null;
create unique index rmm_policies_default_key on rmm_policies (is_default) where is_default;

create trigger rmm_policies_set_updated_at before update on rmm_policies
    for each row execute function set_updated_at();

insert into rmm_policies (id, kind, name, description, is_default, is_built_in, settings) values (
    '019b6500-0000-7000-8000-000000000000', 'endpoint', 'Default',
    'Applies wherever a package names no other.', true, true,
    '{
      "format": 1,
      "email": true,
      "remote_access": true,
      "checks": [
        {"id": "019b6500-0000-7000-8000-000000000001", "name": "High CPU usage",
         "severity": "warning", "enabled": true, "kind": "cpu", "percent": 90, "minutes": 15},
        {"id": "019b6500-0000-7000-8000-000000000002", "name": "High memory usage",
         "severity": "warning", "enabled": true, "kind": "memory", "percent": 90, "minutes": 15},
        {"id": "019b6500-0000-7000-8000-000000000003", "name": "System volume almost full",
         "severity": "critical", "enabled": true, "kind": "disk",
         "free": {"percent": 10}, "volumes": "system"},
        {"id": "019b6500-0000-7000-8000-000000000004", "name": "Volume almost full",
         "severity": "critical", "enabled": true, "kind": "disk",
         "free": {"percent": 5}, "volumes": "all"},
        {"id": "019b6500-0000-7000-8000-000000000005", "name": "Server offline",
         "severity": "critical", "enabled": true, "kind": "offline",
         "minutes": 5, "devices": "servers"}
      ]
    }'
);

-- A policy of each kind, for the sites it is assigned to.
create table rmm_packages (
    id                     uuid primary key,
    short_id               bigint not null default next_short_id('rmm_packages'),
    name                   text not null check (length(btrim(name)) between 1 and 100),
    description            text not null default '' check (length(description) <= 500),
    -- Null: the default Endpoint policy.
    endpoint_policy_id     uuid null,
    -- Null: devices of that type are not patched.
    desktop_policy_id      uuid null,
    server_policy_id       uuid null,
    -- A slot holds a policy of its kind.
    endpoint_kind          text not null generated always as ('endpoint') stored,
    desktop_kind           text not null generated always as ('desktop_updates') stored,
    server_kind            text not null generated always as ('server_updates') stored,
    -- Applies to every site that has none of its own.
    is_default             boolean not null default false,
    -- The one every instance has.
    is_built_in            boolean not null default false,
    created_at             timestamptz not null default now(),
    updated_at             timestamptz not null default now(),
    archived_at            timestamptz null,
    check (archived_at is null or not (is_default or is_built_in)),
    foreign key (endpoint_policy_id, endpoint_kind) references rmm_policies (id, kind),
    foreign key (desktop_policy_id, desktop_kind) references rmm_policies (id, kind),
    foreign key (server_policy_id, server_kind) references rmm_policies (id, kind)
);

create unique index rmm_packages_short_id_key on rmm_packages (short_id);
create unique index rmm_packages_name_key on rmm_packages (lower(name)) where archived_at is null;
create unique index rmm_packages_default_key on rmm_packages (is_default) where is_default;

create trigger rmm_packages_set_updated_at before update on rmm_packages
    for each row execute function set_updated_at();

insert into rmm_packages (id, name, description, endpoint_policy_id, is_default, is_built_in)
values ('019b6500-0000-7000-8000-000000000010', 'Default',
        'Applies to every site that has no other package.',
        '019b6500-0000-7000-8000-000000000000', true, true);

-- The sites with a package of their own.
create table rmm_site_packages (
    site_id    uuid primary key references company_sites (id) on delete cascade,
    package_id uuid not null references rmm_packages (id),
    created_at timestamptz not null default now()
);

create index rmm_site_packages_package_id_idx on rmm_site_packages (package_id);

-- The package and policies that apply to each device: those of its site.
create view rmm_device_policies as
select d.id as device_id,
       k.id as package_id,
       own.package_id is null as package_is_default,
       coalesce(k.endpoint_policy_id, usual.id) as policy_id,
       case d.device_type when 'server' then k.server_policy_id
                          else k.desktop_policy_id end as update_policy_id
from rmm_devices d
left join rmm_site_packages own on own.site_id = d.site_id
join rmm_packages k on case when own.package_id is null then k.is_default
                            else k.id = own.package_id end
join rmm_policies usual on usual.is_default;

alter table rmm_devices
    -- The versions of the policy its agents say they run.
    add column rmm_policy_version    bigint null,
    add column remote_policy_version bigint null,
    -- Remote Access as outpost-remote-agent has it.
    add column remote_access         boolean null,
    -- How many seconds its clock was ahead at the last handshake.
    add column clock_offset          integer null;

-- What devices measured, a row for each minute: averages, and for some also the
-- largest value. A partition for each day (UTC), made and dropped by the server.
create table rmm_metric_samples (
    device_id uuid not null,
    at        timestamptz not null,
    -- 1 cpu (percent), 2 memory used, 3 memory total, 4 swap used, 5 swap total,
    -- 6 volume used, 7 volume total (bytes), 8 sent, 9 received (bytes per second)
    metric    smallint not null check (metric between 1 and 9),
    -- The volume; otherwise empty.
    label     text not null default '',
    average   double precision not null,
    maximum   double precision null
) partition by range (at);

create unique index rmm_metric_samples_key on rmm_metric_samples (device_id, metric, label, at);

-- How far the server has each device's queues. A queue that starts over has
-- another queue_id.
create table rmm_device_queues (
    device_id     uuid not null references rmm_devices (id),
    -- As in agent.proto: 1 minutes, 2 alerts.
    queue         smallint not null check (queue in (1, 2)),
    queue_id      bigint not null,
    last_sequence bigint not null check (last_sequence >= 0),
    primary key (device_id, queue)
);

create table rmm_device_hardware (
    device_id        uuid primary key references rmm_devices (id),
    -- Of the whole inventory, software included, as the agent computed it.
    sha256           bytea not null check (octet_length(sha256) = 32),
    manufacturer     text not null,
    model            text not null,
    serial_number    text not null,
    firmware_version text not null,
    cpu_model        text not null,
    cpu_cores        integer not null,
    cpu_threads      integer not null,
    memory_bytes     bigint not null,
    disks            jsonb not null,
    volumes          jsonb not null,
    adapters         jsonb not null,
    -- When the device last said this, changed or not; and when it changed.
    reported_at      timestamptz not null default now(),
    changed_at       timestamptz not null default now()
);

create table rmm_device_software (
    device_id    uuid not null references rmm_devices (id),
    name         text not null check (name <> ''),
    version      text not null,
    publisher    text not null,
    installed_on date null
);

create index rmm_device_software_device_id_idx on rmm_device_software (device_id, lower(name));

create table rmm_alerts (
    id              uuid primary key,
    device_id       uuid not null references rmm_devices (id),
    -- Where the device was when it opened.
    company_id      uuid not null references companies (id),
    site_id         uuid not null,
    policy_id       uuid not null references rmm_policies (id),
    check_id        uuid not null,
    -- As the check had them when it failed.
    check_name      text not null,
    severity        text not null check (severity in ('warning', 'critical')),
    -- The volume, where a check covers several things; otherwise empty.
    subject         text not null default '',
    message         text not null,
    -- Raised by the server because the device was away.
    is_offline      boolean not null default false,
    opened_at       timestamptz not null,
    acknowledged_at timestamptz null,
    acknowledged_by uuid null references users (id),
    closed_at       timestamptz null,
    closed_by       uuid null references users (id),
    close_reason    text null
        check (close_reason in ('passed', 'by_hand', 'check_removed', 'device_archived')),
    -- Null: none is to be sent, or it has been.
    email_due_at    timestamptz null,
    created_at      timestamptz not null default now(),
    updated_at      timestamptz not null default now(),
    foreign key (site_id, company_id) references company_sites (id, company_id),
    check ((closed_at is null) = (close_reason is null)),
    check ((acknowledged_at is null) = (acknowledged_by is null))
);

create unique index rmm_alerts_open_key on rmm_alerts (device_id, check_id, subject)
    where closed_at is null;
create index rmm_alerts_device_id_idx on rmm_alerts (device_id, opened_at);
create index rmm_alerts_company_id_idx on rmm_alerts (company_id);
create index rmm_alerts_closed_at_idx on rmm_alerts (closed_at);
create index rmm_alerts_email_due_at_idx on rmm_alerts (email_due_at)
    where email_due_at is not null;

create trigger rmm_alerts_set_updated_at before update on rmm_alerts
    for each row execute function set_updated_at();

-- The alert e-mails sent of late, to keep to the limit across restarts.
create table rmm_alert_emails (
    id      uuid primary key,
    sent_at timestamptz not null default now()
);

create index rmm_alert_emails_sent_at_idx on rmm_alert_emails (sent_at);
