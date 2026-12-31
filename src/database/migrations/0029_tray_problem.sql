-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Why a device shows no icon in the tray although its Communicator policy
-- says so, as its agent tells. Empty: it does, or nobody knows.
alter table rmm_devices
    add column tray_problem text not null default '' check (char_length(tray_problem) <= 200);
