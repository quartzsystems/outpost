-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Hypervisors: a third type of device, the virtual machines on one, and which
-- of these is which device.

alter table rmm_devices
    drop constraint rmm_devices_device_type_check,
    add constraint rmm_devices_device_type_check
        check (device_type in ('desktop', 'server', 'hypervisor'));

-- A hypervisor takes the updates policy of servers.
create or replace view rmm_device_policies as
select d.id as device_id,
       k.id as package_id,
       own.package_id is null as package_is_default,
       coalesce(k.endpoint_policy_id, usual.id) as policy_id,
       case d.device_type when 'desktop' then k.desktop_policy_id
                          else k.server_policy_id end as update_policy_id
from rmm_devices d
left join rmm_site_packages own on own.site_id = d.site_id
join rmm_packages k on case when own.package_id is null then k.is_default
                            else k.id = own.package_id end
join rmm_policies usual on usual.is_default;

alter table rmm_device_hardware
    -- The one its firmware tells, as the device wrote it. Empty where it tells
    -- none, and from agents before this.
    add column system_uuid text not null default '',
    -- The same for both ways that systems write one; see model::uuid_key.
    add column uuid_key    text not null default '';

create index rmm_device_hardware_uuid_key_idx on rmm_device_hardware (uuid_key)
    where uuid_key <> '';

-- The virtual machines on a hypervisor, as it last said: each report replaces
-- all of them.
create table rmm_guests (
    host_id           uuid not null references rmm_devices (id) on delete cascade,
    kind              text not null check (kind in ('virtual_machine', 'container')),
    -- The hypervisor's own id for it.
    guest_id          text not null check (guest_id <> ''),
    name              text not null,
    state             text not null
                      check (state in ('running', 'stopped', 'paused', 'saved', 'other')),
    -- The hypervisor's word for a state that is none of these.
    state_word        text not null default '',
    processors        integer not null,
    -- 0 where the hypervisor does not tell, like the storage.
    memory_bytes      bigint not null,
    memory_used_bytes bigint null,
    storage_bytes     bigint not null,
    -- While it runs.
    started_at        timestamptz null,
    os                text not null,
    uuid_key          text not null,
    mac_addresses     text[] not null,
    -- When it was first seen on this hypervisor.
    first_seen_at     timestamptz not null default now(),
    -- The device that it is; see db::guests::rematch.
    device_id         uuid null references rmm_devices (id) on delete set null,
    primary key (host_id, kind, guest_id),
    -- Deferred, for one statement moves a device from one to another.
    constraint rmm_guests_device_id_key unique (device_id) deferrable initially deferred
);

-- When each hypervisor last said which it has.
create table rmm_guest_reports (
    host_id     uuid primary key references rmm_devices (id) on delete cascade,
    reported_at timestamptz not null default now()
);

-- A row while the matches may no longer be right, written in the transaction
-- that changed what they rest on. rmm::guests takes them.
create table rmm_guest_work (
    id bigint generated always as identity primary key
);

create function rmm_guest_work_add() returns trigger language plpgsql as $$
begin
    insert into rmm_guest_work default values;
    return null;
end $$;

create trigger rmm_device_hardware_guest_work_new after insert on rmm_device_hardware
    for each row execute function rmm_guest_work_add();
create trigger rmm_device_hardware_guest_work after update on rmm_device_hardware
    for each row when ((old.uuid_key, old.mac_addresses)
                       is distinct from (new.uuid_key, new.mac_addresses))
    execute function rmm_guest_work_add();
create trigger rmm_devices_guest_work after update of archived_at on rmm_devices
    for each row when (old.archived_at is distinct from new.archived_at)
    execute function rmm_guest_work_add();
