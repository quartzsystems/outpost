-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Functions the tables share.

-- Keeps updated_at current on every UPDATE; shared by all tables.
create function set_updated_at() returns trigger
language plpgsql as $$
begin
    new.updated_at := now();
    return new;
end;
$$;

-- A random nine-digit number not yet used in `tbl`'s short_id column, for
-- addresses such as /organizations/123456789; the API keeps using the UUID.
-- It never starts with 0 and says nothing about how many rows there are or in
-- which order they were added.
create function next_short_id(tbl regclass) returns bigint
language plpgsql volatile as $$
declare
    n bigint;
    taken boolean;
begin
    loop
        n := 100000000 + floor(random() * 900000000)::bigint;
        execute format('select exists (select 1 from %s where short_id = $1)', tbl)
            into taken using n;
        exit when not taken;
    end loop;
    return n;
end
$$;
