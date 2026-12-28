-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Server-side browser sessions. Only the SHA-256 of the session token is stored,
-- so a database leak does not leak usable session cookies. Rows are deleted on
-- logout and expiry; they are not domain data. A session ends at expires_at, or
-- sooner once it is unused (last_seen_at) for the instance's idle timeout.
create table sessions (
    id           uuid primary key,
    token_hash   bytea not null,
    user_id      uuid not null references users (id),
    csrf_token   text not null,
    ip           inet null,
    user_agent   text null,
    last_seen_at timestamptz not null default now(),
    expires_at   timestamptz not null,
    created_at   timestamptz not null default now(),
    updated_at   timestamptz not null default now()
);

create unique index sessions_token_hash_key on sessions (token_hash);
create index sessions_user_id_idx on sessions (user_id);
create index sessions_expires_at_idx on sessions (expires_at);

create trigger sessions_set_updated_at before update on sessions
    for each row execute function set_updated_at();

-- TOTP second factor. The secret is sealed with the 'auth' instance key and the
-- user id as associated data. A row with confirmed_at null is an enrollment that
-- has not been confirmed with a code yet; MFA is on only once it is.
create table user_totp (
    user_id         uuid primary key references users (id),
    secret_sealed   bytea not null,
    confirmed_at    timestamptz null,
    -- The last accepted time step; a code for this step or an earlier one is a replay.
    last_used_step  bigint null,
    -- Wrong codes in a row, across sign-in attempts; reset by a right one.
    failed_attempts integer not null default 0,
    locked_until    timestamptz null,
    created_at      timestamptz not null default now(),
    updated_at      timestamptz not null default now()
);

create trigger user_totp_set_updated_at before update on user_totp
    for each row execute function set_updated_at();

-- Single-use recovery codes. Only the SHA-256 of each normalized code is stored.
create table user_recovery_codes (
    id         uuid primary key,
    user_id    uuid not null references users (id),
    code_hash  bytea not null,
    used_at    timestamptz null,
    created_at timestamptz not null default now()
);

create unique index user_recovery_codes_code_hash_key on user_recovery_codes (code_hash);
create index user_recovery_codes_user_id_idx on user_recovery_codes (user_id);

-- A sign-in halfway done: the password was right and the second factor is still
-- to come. Only the SHA-256 of the cookie's token is stored. Not a session:
-- nothing that checks sessions accepts it.
create table login_challenges (
    id          uuid primary key,
    token_hash  bytea not null,
    user_id     uuid not null references users (id),
    ip          inet null,
    user_agent  text null,
    attempts    integer not null default 0,
    expires_at  timestamptz not null,
    created_at  timestamptz not null default now()
);

create unique index login_challenges_token_hash_key on login_challenges (token_hash);
create index login_challenges_user_id_idx on login_challenges (user_id);
create index login_challenges_expires_at_idx on login_challenges (expires_at);

-- Links e-mailed to reset a forgotten password. Only the SHA-256 of the token
-- is kept; the token itself is only in the e-mail. A link works once, until
-- it expires, and only the newest of a user's links works.
create table password_resets (
    id          uuid primary key,
    user_id     uuid not null references users (id) on delete cascade,
    token_hash  bytea not null unique check (octet_length(token_hash) = 32),
    -- Who sent it: the user themself (null), or an administrator.
    sent_by     uuid references users (id) on delete set null,
    created_at  timestamptz not null default now(),
    expires_at  timestamptz not null
);

create index password_resets_user_id_idx on password_resets (user_id);
