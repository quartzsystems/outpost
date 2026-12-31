-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Whether a device's screen can be shown, and what it can do in a session: as
-- its remote agent said last. Older agents do not say it.
create table remote_desktops (
    device_id  uuid primary key references rmm_devices (id) on delete cascade,
    state      text not null check (state in (
        'ready', 'no_desktop', 'needs_permission', 'needs_consent', 'not_possible',
        'not_available')),
    -- What somebody has to allow in the device's settings.
    missing    text[] not null default '{}'
               check (missing <@ array['screen_recording', 'accessibility']),
    -- For people.
    reason     text not null default '',
    -- [{"can": "block_input", "unavailable": ""}, ...]
    abilities  jsonb not null default '[]',
    updated_at timestamptz not null default now()
);

alter table remote_session_events
    drop constraint remote_session_events_what_check,
    add constraint remote_session_events_what_check check (what in (
        'suspend_input', 'block_input', 'blank_screens', 'stay_awake', 'share_clipboard',
        'secure_attention', 'lock_screen', 'type_clipboard', 'restart', 'restart_safe_mode',
        'returned', 'printing', 'printed', 'sound', 'share_screen', 'screenshot', 'file',
        'transfer', 'credentials_stored', 'credentials_sent', 'credentials_forgotten'));
