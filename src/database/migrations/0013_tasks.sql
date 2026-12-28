-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Tasks, their runs on devices, scheduled tasks and terminals (the RMM
-- component).

update rmm_policies set settings = settings || '{"scripts": true, "terminal": true}';

-- What is reported about runs has a queue of its own on the device.
alter table rmm_device_queues drop constraint rmm_device_queues_queue_check;
alter table rmm_device_queues add constraint rmm_device_queues_queue_check
    check (queue in (1, 2, 3));

create table rmm_tasks (
    id          uuid primary key,
    short_id    bigint not null default next_short_id('rmm_tasks'),
    -- Its latest version, which has everything else.
    version     integer not null check (version >= 1),
    created_at  timestamptz not null default now(),
    updated_at  timestamptz not null default now(),
    -- Kept when deleted: runs name it.
    archived_at timestamptz null
);

create unique index rmm_tasks_short_id_key on rmm_tasks (short_id);

create trigger rmm_tasks_set_updated_at before update on rmm_tasks
    for each row execute function set_updated_at();

-- A task as it was saved. Never changed.
create table rmm_task_versions (
    id              uuid primary key,
    task_id         uuid not null references rmm_tasks (id),
    number          integer not null check (number >= 1),
    name            text not null check (length(btrim(name)) between 1 and 100),
    description     text not null default '' check (length(description) <= 2000),
    kind            text not null check (kind in ('bash', 'batch', 'powershell', 'editor')),
    systems         text[] not null check (
        cardinality(systems) between 1 and 3 and systems <@ array['windows', 'macos', 'linux']),
    timeout_seconds integer not null check (timeout_seconds between 1 and 86400),
    -- Of a plain task.
    script          text null,
    -- Of a Script Editor task: task::Document.
    document        jsonb null,
    -- The version it was restored from.
    restored_from   integer null,
    saved_by        uuid null references users (id),
    saved_at        timestamptz not null default now(),
    check ((kind = 'editor') = (document is not null)),
    check ((kind = 'editor') = (script is null)),
    unique (task_id, number)
);

create table rmm_scheduled_tasks (
    id              uuid primary key,
    short_id        bigint not null default next_short_id('rmm_scheduled_tasks'),
    name            text not null check (length(btrim(name)) between 1 and 100),
    task_id         uuid not null references rmm_tasks (id),
    -- The pinned one; null for always the latest.
    version_id      uuid null references rmm_task_versions (id),
    -- [{"name", "value", "secret"}]; the value of a secret is null.
    parameters      jsonb not null default '[]',
    -- The values of secret parameters, sealed with the 'commands' key and the
    -- id as associated data.
    secrets         bytea null,
    target          text not null check (target in ('devices', 'site', 'company', 'group', 'all')),
    device_ids      uuid[] not null default '{}',
    site_id         uuid null references company_sites (id),
    company_id      uuid null references companies (id),
    group_id        uuid null references rmm_groups (id),
    -- How long a run waits for its device; null for not at all.
    wait_seconds    integer null check (wait_seconds between 60 and 2592000),
    -- rmm::schedule::Schedule, in the time zone's local time.
    schedule        jsonb not null,
    time_zone       text not null,
    -- When it fires next; null when it will not.
    next_at         timestamptz null,
    last_at         timestamptz null,
    paused          boolean not null default false,
    -- Why it paused itself.
    pause_reason    text null,
    -- It will not fire again: it was for one time.
    finished_at     timestamptz null,
    -- It acts with this person's permissions.
    saved_by        uuid not null references users (id),
    created_at      timestamptz not null default now(),
    updated_at      timestamptz not null default now(),
    archived_at     timestamptz null,
    check ((target = 'site') = (site_id is not null)),
    check ((target = 'company') = (company_id is not null)),
    check ((target = 'group') = (group_id is not null)),
    check ((target = 'devices') = (cardinality(device_ids) > 0))
);

create unique index rmm_scheduled_tasks_short_id_key on rmm_scheduled_tasks (short_id);
create index rmm_scheduled_tasks_task_id_idx on rmm_scheduled_tasks (task_id);
create index rmm_scheduled_tasks_due_idx on rmm_scheduled_tasks (next_at)
    where next_at is not null and not paused and archived_at is null;

create trigger rmm_scheduled_tasks_set_updated_at before update on rmm_scheduled_tasks
    for each row execute function set_updated_at();

-- One request to run a task on a set of devices.
create table rmm_jobs (
    id                uuid primary key,
    short_id          bigint not null default next_short_id('rmm_jobs'),
    task_id           uuid not null references rmm_tasks (id),
    version_id        uuid not null references rmm_task_versions (id),
    -- Who, or which scheduled task, started it.
    started_by        uuid null references users (id),
    scheduled_task_id uuid null references rmm_scheduled_tasks (id),
    parameters        jsonb not null default '[]',
    -- As in rmm_scheduled_tasks; null again once every run has ended.
    secrets           bytea null,
    target            text not null check (target in ('devices', 'site', 'company', 'group', 'all')),
    site_id           uuid null references company_sites (id),
    company_id        uuid null references companies (id),
    group_id          uuid null references rmm_groups (id),
    -- A run whose device has not taken it by then is over.
    expires_at        timestamptz not null,
    created_at        timestamptz not null default now(),
    -- When its last run ended.
    finished_at       timestamptz null,
    check (num_nonnulls(started_by, scheduled_task_id) >= 1)
);

create unique index rmm_jobs_short_id_key on rmm_jobs (short_id);
create index rmm_jobs_created_at_idx on rmm_jobs (created_at desc);
create index rmm_jobs_task_id_idx on rmm_jobs (task_id, created_at desc);
create index rmm_jobs_scheduled_task_id_idx on rmm_jobs (scheduled_task_id, created_at desc);
create index rmm_jobs_unfinished_idx on rmm_jobs (expires_at) where finished_at is null;

-- That job on one device.
create table rmm_job_runs (
    id               uuid primary key,
    job_id           uuid not null references rmm_jobs (id),
    device_id        uuid not null references rmm_devices (id),
    -- Where the device was when the job was made.
    company_id       uuid not null references companies (id),
    site_id          uuid not null references company_sites (id),
    status           text not null default 'queued' check (status in (
        'queued', 'sent', 'running', 'succeeded', 'failed', 'timed_out', 'cancelled', 'expired',
        'skipped')),
    -- Why it failed or was skipped, or a task's closing message.
    reason           text not null default '',
    exit_code        integer null,
    created_at       timestamptz not null default now(),
    -- When the device confirmed that it holds it.
    sent_at          timestamptz null,
    started_at       timestamptz null,
    finished_at      timestamptz null,
    -- Somebody wants it stopped; the device has not said that it is.
    cancel_requested boolean not null default false,
    -- Everything it printed, and what of that is stored.
    output_bytes     bigint not null default 0,
    stored_bytes     bigint not null default 0,
    -- Its output was removed after the time it is kept.
    output_removed   boolean not null default false,
    -- What became of each row of a Script Editor task.
    rows             jsonb not null default '[]',
    unique (job_id, device_id)
);

create index rmm_job_runs_device_id_idx on rmm_job_runs (device_id, created_at desc);
create index rmm_job_runs_unfinished_idx on rmm_job_runs (device_id, id)
    where status in ('queued', 'sent', 'running');
create index rmm_job_runs_output_idx on rmm_job_runs (finished_at)
    where stored_bytes > 0;

create table rmm_job_run_output (
    run_id   uuid not null references rmm_job_runs (id) on delete cascade,
    -- Bytes of output before this piece; a gap was left out by the device.
    position bigint not null check (position >= 0),
    -- The Script Editor row it came from, or empty.
    row_id   text not null default '',
    text     text not null,
    primary key (run_id, position)
);

-- What came of each time a scheduled task was due.
create table rmm_scheduled_firings (
    id                uuid primary key,
    scheduled_task_id uuid not null references rmm_scheduled_tasks (id),
    due_at            timestamptz not null,
    fired_at          timestamptz not null default now(),
    -- Null when it was skipped.
    job_id            uuid null references rmm_jobs (id),
    reason            text not null default ''
);

create index rmm_scheduled_firings_task_idx
    on rmm_scheduled_firings (scheduled_task_id, fired_at desc);

create table rmm_terminal_sessions (
    id             uuid primary key,
    short_id       bigint not null default next_short_id('rmm_terminal_sessions'),
    device_id      uuid not null references rmm_devices (id),
    company_id     uuid not null references companies (id),
    user_id        uuid not null references users (id),
    -- The address the user opened it from.
    ip             inet null,
    shell          text not null check (shell in ('powershell', 'command_prompt', 'login_shell')),
    created_at     timestamptz not null default now(),
    -- When the device had the shell running.
    started_at     timestamptz null,
    ended_at       timestamptz null,
    end_reason     text null,
    bytes_typed    bigint not null default 0,
    bytes_shown    bigint not null default 0,
    check ((ended_at is null) = (end_reason is null))
);

create index rmm_terminal_sessions_device_idx on rmm_terminal_sessions (device_id, created_at desc);
create index rmm_terminal_sessions_open_idx on rmm_terminal_sessions (device_id)
    where ended_at is null;
