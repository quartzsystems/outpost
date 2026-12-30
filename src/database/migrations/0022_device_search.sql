-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Finding devices by anything: their addresses as text of their own, and
-- indexes for "contains".

alter table rmm_device_hardware
    -- Those of all adapters, with a space between two. Only valid ones.
    add column ip_addresses  text not null default '',
    add column mac_addresses text not null default '';

create function pg_temp.valid_ip(address text) returns text language plpgsql as $$
begin
    return host(address::inet);
exception when others then
    return null;
end $$;

update rmm_device_hardware h set
    ip_addresses = coalesce((
        select string_agg(ip, ' ' order by first) from (
            select pg_temp.valid_ip(ip) as ip, min(a.n * 1000 + i.n) as first
            from jsonb_array_elements(h.adapters) with ordinality a (adapter, n),
                 jsonb_array_elements_text(a.adapter -> 'ip_addresses') with ordinality i (ip, n)
            group by 1) valid
        where ip is not null), ''),
    mac_addresses = coalesce((
        select string_agg(mac, ' ' order by first) from (
            select replace(a.adapter ->> 'hardware_address', ' ', '') as mac, min(a.n) as first
            from jsonb_array_elements(h.adapters) with ordinality a (adapter, n)
            group by 1) known
        where mac <> ''), '');

-- pg_trgm comes with PostgreSQL, but some systems have it in a package of its
-- own (postgresql-contrib). Without it everything is found all the same, only
-- not as fast.
do $$
begin
    create extension if not exists pg_trgm;
    create index rmm_devices_search_idx on rmm_devices using gin (
        name gin_trgm_ops, friendly_name gin_trgm_ops, last_user gin_trgm_ops,
        (os_name || ' ' || os_version) gin_trgm_ops);
    create index rmm_device_hardware_search_idx on rmm_device_hardware using gin (
        serial_number gin_trgm_ops, ip_addresses gin_trgm_ops, mac_addresses gin_trgm_ops,
        (manufacturer || ' ' || model) gin_trgm_ops);
    create index companies_name_search_idx on companies using gin (name gin_trgm_ops);
    create index company_sites_name_search_idx on company_sites using gin (name gin_trgm_ops);
exception when undefined_file or feature_not_supported or insufficient_privilege
            or undefined_object then
    raise notice 'pg_trgm is not available: searching devices goes without an index';
end $$;
