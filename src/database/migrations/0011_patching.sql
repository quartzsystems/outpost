-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- How a device stands with its updates (the RMM component). A device without
-- a row has never said.
create table rmm_device_patching (
    device_id             uuid primary key references rmm_devices (id),
    -- Of the updates its policy covers.
    installed             integer not null default 0 check (installed >= 0),
    pending               integer not null default 0 check (pending >= 0),
    missing               integer not null default 0 check (missing >= 0),
    -- Since when its system wants a restart; null if it does not.
    restart_pending_since timestamptz null
);
