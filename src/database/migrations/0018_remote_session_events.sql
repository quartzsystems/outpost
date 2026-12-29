-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- What was used in a remote desktop session, and when.
create table remote_session_events (
    id         bigint generated always as identity primary key,
    session_id uuid not null references remote_sessions (id) on delete cascade,
    at         timestamptz not null default now(),
    what       text not null check (what in (
        'suspend_input', 'block_input', 'blank_screens', 'stay_awake', 'share_clipboard',
        'secure_attention', 'type_clipboard', 'restart', 'restart_safe_mode', 'returned')),
    -- On or off, for what can be switched.
    is_on      boolean null
);

create index remote_session_events_session_idx on remote_session_events (session_id, id);

alter table remote_sessions
    -- Of the pictures, as the device says; empty until it does.
    add column codec text not null default '' check (codec in ('', 'h264', 'tiles', 'plain')),
    -- Since when the device is awaited that restarts for the session.
    add column waiting_since timestamptz null;
