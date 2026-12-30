-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- How full a device's volumes were when it last measured them, so that this
-- is known without looking through its measurements. It is written every few
-- minutes at most.

create table rmm_device_storage (
    device_id   uuid primary key references rmm_devices (id),
    at          timestamptz not null,
    -- [{"name", "used_bytes", "total_bytes"}], in the order the device gives.
    volumes     jsonb not null,
    total_bytes bigint not null check (total_bytes >= 0),
    free_bytes  bigint not null check (free_bytes >= 0)
) with (fillfactor = 80);
