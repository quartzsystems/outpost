-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- What else is used in a remote desktop session, the files that went from one
-- side to the other, and who has credentials stored on which device. The
-- credentials themselves are never here.

alter table remote_session_events
    drop constraint remote_session_events_what_check,
    add constraint remote_session_events_what_check check (what in (
        'suspend_input', 'block_input', 'blank_screens', 'stay_awake', 'share_clipboard',
        'secure_attention', 'type_clipboard', 'restart', 'restart_safe_mode', 'returned',
        'printing', 'printed', 'sound', 'share_screen', 'screenshot', 'file', 'transfer',
        'credentials_stored', 'credentials_sent', 'credentials_forgotten')),
    -- Of something that was printed.
    add column pages      integer null,
    -- Of a file or a transfer: whether it went to the device.
    add column to_device  boolean null,
    -- A file's on the device, or the folder a transfer went to or came from.
    add column path       text null,
    add column size       bigint null,
    -- Of a file, as the side that received it worked it out.
    add column sha256     bytea null check (length(sha256) = 32),
    -- Which transfer, and which file of it.
    add column transfer   bigint null,
    add column file_index bigint null,
    -- Of a transfer: files that arrived, files that did not, and how it ended.
    add column files      bigint null,
    add column failed     bigint null,
    add column ended      text null;

-- A device tells of these again after a lost connection.
create unique index remote_session_events_file_key
    on remote_session_events (session_id, transfer, file_index) where what = 'file';
create unique index remote_session_events_transfer_key
    on remote_session_events (session_id, transfer) where what = 'transfer';

create table remote_credentials (
    device_id    uuid not null references rmm_devices (id) on delete cascade,
    user_id      uuid not null references users (id) on delete cascade,
    stored_at    timestamptz not null default now(),
    -- Since when the device is to forget them; it may be offline.
    forget_since timestamptz null,
    primary key (device_id, user_id)
);
create index remote_credentials_user_idx on remote_credentials (user_id);
