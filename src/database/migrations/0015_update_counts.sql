-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Counts what a change of rmm_device_updates took away and what it brought,
-- without matching the two versions of each row: how many there are is not
-- known when that is planned, and it took as long as their number squared.
create or replace function rmm_updates_changed() returns trigger language plpgsql as $$
begin
    perform rmm_note_updates(array_agg(device_id), array_agg(update_id), array_agg(status),
                             array_agg(n))
    from (select device_id, update_id, status, 1 as n from new_rows where status is not null
          union all
          select device_id, update_id, status, -1 from old_rows where status is not null) c
    having count(*) > 0;
    return null;
end $$;
