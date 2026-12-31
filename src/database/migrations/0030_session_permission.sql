-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Whether whoever was at the device allowed a remote session, as the device
-- says: it is what asks, by the Communicator policy.
alter table remote_sessions
    -- Null: nobody was asked.
    add column asked_at        timestamptz null,
    add column answer          text null check (answer in ('allowed', 'denied', 'unanswered')),
    add column answered_at     timestamptz null,
    -- Who was signed in there then; empty: nobody.
    add column asked_person    text not null default '' check (char_length(asked_person) <= 200),
    -- Whether somebody at the device ended the session.
    add column ended_by_person boolean not null default false,
    add constraint remote_sessions_answered_when
        check ((answer is null) = (answered_at is null) and (answer is null or asked_at is not null));

-- `permission`: asked again, for another logon session on the device.
alter table remote_session_events
    drop constraint remote_session_events_what_check,
    add constraint remote_session_events_what_check check (what in (
        'suspend_input', 'block_input', 'blank_screens', 'stay_awake', 'share_clipboard',
        'secure_attention', 'lock_screen', 'type_clipboard', 'restart', 'restart_safe_mode',
        'returned', 'printing', 'printed', 'sound', 'share_screen', 'screenshot', 'file',
        'transfer', 'credentials_stored', 'credentials_sent', 'credentials_forgotten',
        'permission'));
