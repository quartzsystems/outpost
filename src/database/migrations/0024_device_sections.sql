-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- What only some devices have or tell, beside their hardware. A section is null
-- while the device has not reported it, which agents before this did not. The
-- texts and names in them are the customer's: they are shown only to people
-- who may see the device.
create table rmm_device_sections (
    device_id uuid primary key references rmm_devices (id) on delete cascade,
    tpm jsonb,
    graphics_cards jsonb,
    peripherals jsonb,
    user_accounts jsonb,
    shares jsonb,
    -- Those that the device's system does not have or tell.
    not_available text[] not null default '{}',
    -- Of the adapters' addresses. They are renewed all the time, which does not
    -- make it another inventory.
    leases jsonb not null default '[]'
);
