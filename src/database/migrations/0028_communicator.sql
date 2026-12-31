-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Communicator policies: what the person at a device sees of Outpost, and
-- whether they are asked before a remote session. A fourth kind of policy,
-- with a slot in every package.

alter table rmm_policies
    drop constraint rmm_policies_kind_check,
    add constraint rmm_policies_kind_check
        check (kind in ('endpoint', 'desktop_updates', 'server_updates', 'communicator'));

alter table rmm_packages
    -- Null: its devices show nothing and ask nothing.
    add column communicator_policy_id uuid null,
    add column communicator_kind text not null generated always as ('communicator') stored,
    add foreign key (communicator_policy_id, communicator_kind) references rmm_policies (id, kind);

-- The icon a Communicator policy has of its own: a PNG that the server drew
-- itself from what was uploaded, small enough for one message to an agent.
create table rmm_policy_icons (
    policy_id  uuid primary key references rmm_policies (id) on delete cascade,
    png        bytea not null check (octet_length(png) between 1 and 32768),
    updated_at timestamptz not null default now()
);

create or replace view rmm_device_policies as
select d.id as device_id,
       k.id as package_id,
       own.package_id is null as package_is_default,
       coalesce(k.endpoint_policy_id, usual.id) as policy_id,
       case d.device_type when 'desktop' then k.desktop_policy_id
                          else k.server_policy_id end as update_policy_id,
       k.communicator_policy_id
from rmm_devices d
left join rmm_site_packages own on own.site_id = d.site_id
join rmm_packages k on case when own.package_id is null then k.is_default
                            else k.id = own.package_id end
join rmm_policies usual on usual.is_default;

-- Settings of a Communicator policy are nothing to patching.
drop trigger rmm_policies_update_work on rmm_policies;
create trigger rmm_policies_update_work after update of settings on rmm_policies
    for each row when (new.kind in ('desktop_updates', 'server_updates')
                       and old.settings is distinct from new.settings)
    execute function rmm_update_work_policy();
