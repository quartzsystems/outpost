// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Jobs, their runs on devices, and what those printed.

use std::collections::{BTreeMap, HashMap, HashSet};

use model::{
    CompanyId, DeviceId, JobId, OffsetDateTime, OsFamily, RunCounts, RunId, RunRef, RunStatus,
    ScheduledTaskId, SiteId, Target, TaskId, TaskKind, TaskVersionId, UserId,
};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{Error, companies::patterns};

fn corrupt(e: impl std::fmt::Display) -> Error {
    Error::Corrupt(e.to_string())
}

fn uuids(only: Option<&[CompanyId]>) -> Option<Vec<Uuid>> {
    only.map(|o| o.iter().map(CompanyId::as_uuid).collect())
}

/// A device a job is for, and whether it may run it.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub device: DeviceId,
    pub company: CompanyId,
    pub site: SiteId,
    /// Its friendly name.
    pub name: String,
    pub family: OsFamily,
    /// Its policy has Scripts on.
    pub scripts: bool,
    pub policy: String,
}

/// The devices a target stands for now, archived ones left out, by id.
pub async fn candidates<'e>(
    ex: impl PgExecutor<'e>,
    target: &Target,
) -> Result<Vec<Candidate>, Error> {
    let (mut devices, mut site, mut company, mut group) = (None, None, None, None);
    match target {
        Target::Devices(ids) => {
            devices = Some(ids.iter().map(DeviceId::as_uuid).collect::<Vec<_>>());
        }
        Target::Site(id) => site = Some(id.as_uuid()),
        Target::Company(id) => company = Some(id.as_uuid()),
        Target::Group(id) => group = Some(id.as_uuid()),
        Target::All => {}
    }
    sqlx::query!(
        r#"select d.id, d.company_id, d.site_id, d.friendly_name, d.os_family, p.name as policy,
                  (p.settings ->> 'scripts')::boolean as "scripts!"
           from rmm_devices d
           join rmm_device_policies e on e.device_id = d.id
           join rmm_policies p on p.id = e.policy_id
           where d.archived_at is null
             and ($1::uuid[] is null or d.id = any($1))
             and ($2::uuid is null or d.site_id = $2)
             and ($3::uuid is null or d.company_id = $3)
             and ($4::uuid is null or exists (
                 select 1 from rmm_group_members m where m.group_id = $4 and m.device_id = d.id))
           order by d.id"#,
        devices.as_deref(),
        site,
        company,
        group,
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Candidate {
            device: DeviceId::from_uuid(r.id),
            company: CompanyId::from_uuid(r.company_id),
            site: SiteId::from_uuid(r.site_id),
            name: r.friendly_name,
            family: r.os_family.parse().map_err(corrupt)?,
            scripts: r.scripts,
            policy: r.policy,
        })
    })
    .collect()
}

/// What a job has its devices do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Task {
        task: TaskId,
        version: TaskVersionId,
    },
    /// Look for the updates they need.
    Assess,
    /// Install all that are pending or missing.
    InstallAll,
    /// Install these, as their maker names them: id and revision.
    Install(Vec<(Uuid, i32)>),
    Restart {
        delay_seconds: i32,
    },
}

impl What {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Task { .. } => "task",
            Self::Assess => "assess",
            Self::InstallAll => "install_all",
            Self::Install(_) => "install",
            Self::Restart { .. } => "restart",
        }
    }

    fn read(
        kind: &str,
        task: Option<Uuid>,
        version: Option<Uuid>,
        updates: Value,
        delay_seconds: i32,
    ) -> Result<Self, Error> {
        Ok(match (kind, task.zip(version)) {
            ("task", Some((task, version))) => Self::Task {
                task: TaskId::from_uuid(task),
                version: TaskVersionId::from_uuid(version),
            },
            ("assess", _) => Self::Assess,
            ("install_all", _) => Self::InstallAll,
            ("install", _) => Self::Install(serde_json::from_value(updates).map_err(corrupt)?),
            ("restart", _) => Self::Restart { delay_seconds },
            _ => return Err(corrupt(format!("job kind {kind}"))),
        })
    }
}

#[derive(Debug, Clone)]
pub struct NewJob<'a> {
    pub id: JobId,
    pub what: What,
    pub started_by: Option<UserId>,
    pub scheduled: Option<ScheduledTaskId>,
    /// `[{"name", "value", "secret"}]`, the values of secrets null.
    pub parameters: Value,
    /// The values of secrets, sealed with the job's id.
    pub secrets: Option<Vec<u8>>,
    pub target: &'a Target,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub struct NewRun {
    pub device: DeviceId,
    pub company: CompanyId,
    pub site: SiteId,
    /// Queued, or over from the beginning.
    pub status: RunStatus,
    pub reason: String,
}

/// Stores a job with all its runs; its short id.
pub async fn create(
    conn: &mut PgConnection,
    job: &NewJob<'_>,
    runs: &[NewRun],
) -> Result<i64, Error> {
    let waiting = runs.iter().any(|r| !r.status.is_over());
    let (site, company, group) = match job.target {
        Target::Site(id) => (Some(id.as_uuid()), None, None),
        Target::Company(id) => (None, Some(id.as_uuid()), None),
        Target::Group(id) => (None, None, Some(id.as_uuid())),
        _ => (None, None, None),
    };
    let task = match job.what {
        What::Task { task, version } => Some((task.as_uuid(), version.as_uuid())),
        _ => None,
    };
    let updates = match &job.what {
        What::Install(updates) => serde_json::to_value(updates).map_err(corrupt)?,
        _ => Value::Array(Vec::new()),
    };
    let delay = match job.what {
        What::Restart { delay_seconds } => delay_seconds,
        _ => 0,
    };
    let short_id = sqlx::query_scalar!(
        "insert into rmm_jobs (id, task_id, version_id, started_by, scheduled_task_id, parameters,
                               secrets, target, site_id, company_id, expires_at, finished_at,
                               group_id, kind, updates, delay_seconds)
         values ($1, $2, $3, $4, $5, $6, case when $12 then $7::bytea end, $8, $9, $10, $11,
                 case when not $12 then now() end, $13, $14, $15, $16)
         returning short_id",
        job.id.as_uuid(),
        task.map(|t| t.0),
        task.map(|t| t.1),
        job.started_by.map(|u| u.as_uuid()),
        job.scheduled.map(|s| s.as_uuid()),
        job.parameters,
        job.secrets,
        job.target.kind(),
        site,
        company,
        job.expires_at,
        waiting,
        group,
        job.what.kind(),
        updates,
        delay,
    )
    .fetch_one(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = runs.iter().map(|_| Uuid::now_v7()).collect();
    let devices: Vec<Uuid> = runs.iter().map(|r| r.device.as_uuid()).collect();
    let companies: Vec<Uuid> = runs.iter().map(|r| r.company.as_uuid()).collect();
    let sites: Vec<Uuid> = runs.iter().map(|r| r.site.as_uuid()).collect();
    let statuses: Vec<String> = runs.iter().map(|r| r.status.as_str().to_owned()).collect();
    let reasons: Vec<String> = runs.iter().map(|r| r.reason.clone()).collect();
    sqlx::query!(
        "insert into rmm_job_runs (id, job_id, device_id, company_id, site_id, status, reason,
                                   finished_at)
         select i, $1, d, c, s, st, re, case when st <> 'queued' then now() end
         from unnest($2::uuid[], $3::uuid[], $4::uuid[], $5::uuid[], $6::text[], $7::text[])
              as t (i, d, c, s, st, re)",
        job.id.as_uuid(),
        &ids,
        &devices,
        &companies,
        &sites,
        &statuses,
        &reasons,
    )
    .execute(conn)
    .await?;
    Ok(short_id)
}

/// A run its device has not confirmed, with all it needs to know.
#[derive(Debug, Clone)]
pub struct Pending {
    pub run: RunId,
    pub job: JobId,
    pub device: DeviceId,
    pub what: What,
    pub parameters: Value,
    pub secrets: Option<Vec<u8>>,
    /// The built-in variables about the device.
    pub about: Vec<(&'static str, String)>,
}

/// Runs waiting for these devices, oldest first; those of all if `None`.
/// Only for devices that trust `key`: others would refuse them.
pub async fn pending<'e>(
    ex: impl PgExecutor<'e>,
    key: &[u8],
    devices: Option<&[DeviceId]>,
    job: Option<JobId>,
) -> Result<Vec<Pending>, Error> {
    let devices: Option<Vec<Uuid>> = devices.map(|d| d.iter().map(DeviceId::as_uuid).collect());
    sqlx::query!(
        r#"select r.id, r.job_id, r.device_id, j.kind, j.task_id, j.version_id, j.updates,
                  j.delay_seconds, j.parameters, j.secrets,
                  d.name, d.friendly_name, d.os_name, d.os_version, d.arch, d.device_type,
                  d.last_restart_at, c.name as company, s.name as site
           from rmm_job_runs r
           join rmm_jobs j on j.id = r.job_id
           join rmm_devices d on d.id = r.device_id
           join companies c on c.id = d.company_id
           join company_sites s on s.id = d.site_id
           where r.status = 'queued' and j.expires_at > now() and d.archived_at is null
             and d.command_key = $1
             and ($2::uuid[] is null or r.device_id = any($2))
             and ($3::uuid is null or r.job_id = $3)
           order by r.id"#,
        key,
        devices.as_deref(),
        job.map(|j| j.as_uuid()),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Pending {
            run: RunId::from_uuid(r.id),
            job: JobId::from_uuid(r.job_id),
            device: DeviceId::from_uuid(r.device_id),
            what: What::read(&r.kind, r.task_id, r.version_id, r.updates, r.delay_seconds)?,
            parameters: r.parameters,
            secrets: r.secrets,
            about: vec![
                ("device_id", r.device_id.to_string()),
                ("device_name", r.name),
                ("device_friendly_name", r.friendly_name),
                ("device_os", r.os_name),
                ("device_os_version", r.os_version),
                ("device_architecture", r.arch),
                // For a script, a hypervisor is what it was before there was
                // such a type.
                ("device_type", r.device_type.replace("hypervisor", "server")),
                (
                    "device_last_restart",
                    r.last_restart_at
                        .and_then(|t| {
                            t.format(&time::format_description::well_known::Rfc3339)
                                .ok()
                        })
                        .unwrap_or_default(),
                ),
                ("company", r.company),
                ("site", r.site),
            ],
        })
    })
    .collect()
}

/// Runs of these devices that somebody wants stopped, and that are not over.
pub async fn to_cancel<'e>(ex: impl PgExecutor<'e>, device: DeviceId) -> Result<Vec<RunId>, Error> {
    Ok(sqlx::query_scalar!(
        "select id from rmm_job_runs
         where device_id = $1 and cancel_requested and status in ('sent', 'running')",
        device.as_uuid()
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(RunId::from_uuid)
    .collect())
}

/// What a device said about one of its runs.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The latest, if it said any.
    pub status: Option<RunStatus>,
    pub sent_at: Option<OffsetDateTime>,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    pub exit_code: Option<i32>,
    pub reason: String,
    pub output_bytes: i64,
    pub rows: Option<Value>,
    /// Position, row and text.
    pub output: Vec<(i64, String, String)>,
}

/// A run that changed.
#[derive(Debug, Clone)]
pub struct Changed {
    pub run: RunRef,
    pub status: RunStatus,
    pub reason: String,
    pub exit_code: Option<i32>,
    pub sent_at: Option<OffsetDateTime>,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    /// It is not over, and somebody wants it stopped.
    pub stop: bool,
}

macro_rules! changed {
    ($rows:expr) => {
        $rows
            .into_iter()
            .map(|r| {
                let status: RunStatus = r.status.parse().map_err(corrupt)?;
                Ok(Changed {
                    run: RunRef {
                        run: RunId::from_uuid(r.id),
                        job: JobId::from_uuid(r.job_id),
                        device: DeviceId::from_uuid(r.device_id),
                        company: CompanyId::from_uuid(r.company_id),
                    },
                    status,
                    reason: r.reason,
                    exit_code: r.exit_code,
                    sent_at: r.sent_at,
                    started_at: r.started_at,
                    finished_at: r.finished_at,
                    stop: r.cancel_requested && !status.is_over(),
                })
            })
            .collect::<Result<Vec<Changed>, Error>>()
    };
}

/// What is stored of one run's output at most: a device sends less.
const OUTPUT_LIMIT: i64 = 1_100_000;

/// Stores what devices said. What is not about a run of that device is
/// ignored, and so is anything about one that has ended. A run that this
/// server gave up on while the device had it after all goes on. Call it in a
/// transaction.
pub async fn report(
    conn: &mut PgConnection,
    reports: &BTreeMap<(DeviceId, RunId), Report>,
) -> Result<Vec<Changed>, Error> {
    let ids: Vec<Uuid> = reports.keys().map(|(_, r)| r.as_uuid()).collect();
    let stored: HashMap<Uuid, (Uuid, i64)> = sqlx::query!(
        "select id, device_id, stored_bytes from rmm_job_runs where id = any($1)
         order by id for update",
        &ids
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| (r.id, (r.device_id, r.stored_bytes)))
    .collect();

    let (mut runs, mut positions, mut rows, mut texts) = (vec![], vec![], vec![], vec![]);
    let (mut upd, mut statuses, mut reasons, mut exits) = (vec![], vec![], vec![], vec![]);
    let (mut sent, mut started, mut finished) = (vec![], vec![], vec![]);
    let (mut printed, mut added, mut row_states) = (vec![], vec![], vec![]);
    for ((device, run), report) in reports {
        let Some((of, mut size)) = stored.get(&run.as_uuid()).copied() else {
            continue;
        };
        if of != device.as_uuid() {
            continue;
        }
        let before = size;
        for (position, row, text) in &report.output {
            let length = i64::try_from(text.len()).unwrap_or(i64::MAX);
            if size.saturating_add(length) > OUTPUT_LIMIT {
                continue;
            }
            size += length;
            runs.push(run.as_uuid());
            positions.push(*position);
            rows.push(row.clone());
            texts.push(text.clone());
        }
        upd.push(run.as_uuid());
        statuses.push(report.status.map(|s| s.as_str().to_owned()));
        reasons.push(report.reason.clone());
        exits.push(report.exit_code);
        sent.push(report.sent_at);
        started.push(report.started_at);
        finished.push(report.finished_at);
        printed.push(report.output_bytes);
        added.push(size - before);
        row_states.push(report.rows.clone());
    }
    if !runs.is_empty() {
        sqlx::query!(
            "insert into rmm_job_run_output (run_id, position, row_id, text)
             select * from unnest($1::uuid[], $2::bigint[], $3::text[], $4::text[])
             on conflict do nothing",
            &runs,
            &positions,
            &rows,
            &texts,
        )
        .execute(&mut *conn)
        .await?;
    }
    if upd.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query!(
        "update rmm_job_runs r set output_bytes = greatest(r.output_bytes, n.printed),
                                   stored_bytes = r.stored_bytes + n.added
         from unnest($1::uuid[], $2::bigint[], $3::bigint[]) as n (id, printed, added)
         where r.id = n.id and (n.added > 0 or n.printed > r.output_bytes)",
        &upd,
        &printed,
        &added,
    )
    .execute(&mut *conn)
    .await?;
    let changed = sqlx::query!(
        r#"update rmm_job_runs r set
               status = n.status,
               reason = n.reason,
               exit_code = n.exit_code,
               sent_at = coalesce(r.sent_at, n.sent_at, n.started_at, n.finished_at),
               started_at = coalesce(r.started_at, n.started_at),
               finished_at = n.finished_at,
               rows = coalesce(n.rows, r.rows)
           from unnest($1::uuid[], $2::text[], $3::text[], $4::integer[], $5::timestamptz[],
                       $6::timestamptz[], $7::timestamptz[], $8::jsonb[])
                as n (id, status, reason, exit_code, sent_at, started_at, finished_at, rows)
           where r.id = n.id and n.status is not null
             and case r.status
                     when 'queued' then true
                     when 'sent' then n.status <> 'sent'
                     when 'running' then n.status not in ('sent', 'running')
                     when 'expired' then r.sent_at is null
                     when 'cancelled' then r.sent_at is null
                     else false
                 end
           returning r.id, r.job_id, r.device_id, r.company_id, r.status, r.reason, r.exit_code,
                     r.sent_at, r.started_at, r.finished_at, r.cancel_requested"#,
        &upd,
        &statuses as &[Option<String>],
        &reasons,
        &exits as &[Option<i32>],
        &sent as &[Option<OffsetDateTime>],
        &started as &[Option<OffsetDateTime>],
        &finished as &[Option<OffsetDateTime>],
        &row_states as &[Option<Value>],
    )
    .fetch_all(&mut *conn)
    .await?;
    let changed = changed!(changed)?;
    settle(conn, &changed).await?;
    Ok(changed)
}

/// Notes which of these runs' jobs are finished now. The secrets of one that
/// is are gone with it.
async fn settle(conn: &mut PgConnection, changed: &[Changed]) -> Result<(), Error> {
    let jobs: HashSet<Uuid> = changed.iter().map(|c| c.run.job.as_uuid()).collect();
    let mut jobs: Vec<Uuid> = jobs.into_iter().collect();
    jobs.sort_unstable();
    if jobs.is_empty() {
        return Ok(());
    }
    // Locked first: two that end a job's last runs at once must not both see
    // the other's as unfinished.
    sqlx::query!(
        "select id from rmm_jobs where id = any($1) order by id for update",
        &jobs
    )
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_jobs j set
             finished_at = case when o.open then null else coalesce(j.finished_at, now()) end,
             secrets = case when o.open then j.secrets end
         from (select i as id, exists (select 1 from rmm_job_runs r
                                       where r.job_id = i
                                         and r.status in ('queued', 'sent', 'running')) as open
               from unnest($1::uuid[]) i) o
         where j.id = o.id and (j.finished_at is null) <> o.open",
        &jobs
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Ends the runs whose device did not take them in time.
pub async fn expire(conn: &mut PgConnection) -> Result<Vec<Changed>, Error> {
    let changed = sqlx::query!(
        "update rmm_job_runs r set status = 'expired', finished_at = now(),
                                   reason = 'the device did not connect in time'
         from rmm_jobs j
         where j.id = r.job_id and j.finished_at is null and j.expires_at <= now()
           and r.status = 'queued'
         returning r.id, r.job_id, r.device_id, r.company_id, r.status, r.reason, r.exit_code,
                   r.sent_at, r.started_at, r.finished_at, r.cancel_requested"
    )
    .fetch_all(&mut *conn)
    .await?;
    let changed = changed!(changed)?;
    settle(conn, &changed).await?;
    Ok(changed)
}

/// Which runs to stop.
#[derive(Debug, Clone, Copy)]
pub enum Stop {
    Job(JobId),
    Run(RunId),
    /// Everything on a device that is being archived.
    Device(DeviceId),
}

/// Stops what is not over. Runs that wait are over at once; those the device
/// has are, once it says so, unless it is being archived and will not. Every
/// run this touches is returned: tell their devices.
pub async fn cancel(
    conn: &mut PgConnection,
    what: Stop,
    only: Option<&[CompanyId]>,
    reason: &str,
) -> Result<Vec<Changed>, Error> {
    let only = uuids(only);
    let (job, run, device) = match what {
        Stop::Job(id) => (Some(id.as_uuid()), None, None),
        Stop::Run(id) => (None, Some(id.as_uuid()), None),
        Stop::Device(id) => (None, None, Some(id.as_uuid())),
    };
    let changed = sqlx::query!(
        "update rmm_job_runs r set
             cancel_requested = true,
             status = case when r.status = 'queued' or $3::uuid is not null then 'cancelled'
                           else r.status end,
             reason = case when r.status = 'queued' or $3::uuid is not null then $5
                           else r.reason end,
             finished_at = case when r.status = 'queued' or $3::uuid is not null then now() end
         where r.status in ('queued', 'sent', 'running')
           and ($1::uuid is null or r.job_id = $1)
           and ($2::uuid is null or r.id = $2)
           and ($3::uuid is null or r.device_id = $3)
           and ($4::uuid[] is null or r.company_id = any($4))
         returning r.id, r.job_id, r.device_id, r.company_id, r.status, r.reason, r.exit_code,
                   r.sent_at, r.started_at, r.finished_at, r.cancel_requested",
        job,
        run,
        device,
        only.as_deref(),
        reason,
    )
    .fetch_all(&mut *conn)
    .await?;
    let changed = changed!(changed)?;
    settle(conn, &changed).await?;
    Ok(changed)
}

/// A job with the names of what it is about, and how it stands on the devices
/// its reader may see.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: JobId,
    pub short_id: i64,
    pub task_id: TaskId,
    pub task_short_id: i64,
    /// As it was called in the version that ran.
    pub task_name: String,
    pub task_deleted: bool,
    pub kind: TaskKind,
    pub version_id: TaskVersionId,
    pub version: i32,
    pub started_by: Option<(UserId, String)>,
    /// Id, short id and name.
    pub scheduled: Option<(ScheduledTaskId, i64, String)>,
    pub parameters: Value,
    pub target: String,
    pub site_name: Option<String>,
    pub company_name: Option<String>,
    /// Of the group it was for, also of one that is deleted.
    pub group_name: Option<String>,
    pub expires_at: OffsetDateTime,
    pub created_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
    pub counts: RunCounts,
}

macro_rules! jobs {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            // $1 is always the companies the reader may see.
            r#"select j.id, j.short_id, t.id as task_id, t.short_id as task_short_id,
                      v.name as task_name, t.archived_at is not null as "task_deleted!", v.kind,
                      v.id as version_id, v.number, j.started_by, j.scheduled_task_id, j.parameters,
                      j.target, j.expires_at, j.created_at, j.finished_at,
                      (select btrim(u.first_name || ' ' || u.last_name) from users u
                       where u.id = j.started_by) as starter,
                      (select s.short_id from rmm_scheduled_tasks s
                       where s.id = j.scheduled_task_id) as scheduled_short_id,
                      (select s.name from rmm_scheduled_tasks s
                       where s.id = j.scheduled_task_id) as scheduled_name,
                      (select s.name from company_sites s where s.id = j.site_id) as site_name,
                      (select c.name from companies c where c.id = j.company_id) as company_name,
                      (select g.name from rmm_groups g where g.id = j.group_id) as group_name,
                      n.queued as "queued!", n.sent as "sent!", n.running as "running!",
                      n.succeeded as "succeeded!", n.failed as "failed!",
                      n.timed_out as "timed_out!", n.cancelled as "cancelled!",
                      n.expired as "expired!", n.skipped as "skipped!"
               from rmm_jobs j
               join rmm_tasks t on t.id = j.task_id
               join rmm_task_versions v on v.id = j.version_id
               cross join lateral (
                   select count(*) filter (where r.status = 'queued') as queued,
                          count(*) filter (where r.status = 'sent') as sent,
                          count(*) filter (where r.status = 'running') as running,
                          count(*) filter (where r.status = 'succeeded') as succeeded,
                          count(*) filter (where r.status = 'failed') as failed,
                          count(*) filter (where r.status = 'timed_out') as timed_out,
                          count(*) filter (where r.status = 'cancelled') as cancelled,
                          count(*) filter (where r.status = 'expired') as expired,
                          count(*) filter (where r.status = 'skipped') as skipped
                   from rmm_job_runs r
                   where r.job_id = j.id and ($1::uuid[] is null or r.company_id = any($1))) n "#
                + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Job {
                id: JobId::from_uuid(r.id),
                short_id: r.short_id,
                task_id: TaskId::from_uuid(r.task_id),
                task_short_id: r.task_short_id,
                task_name: r.task_name,
                task_deleted: r.task_deleted,
                kind: r.kind.parse().map_err(corrupt)?,
                version_id: TaskVersionId::from_uuid(r.version_id),
                version: r.number,
                started_by: r.started_by.map(UserId::from_uuid).zip(r.starter),
                scheduled: r
                    .scheduled_task_id
                    .map(ScheduledTaskId::from_uuid)
                    .zip(r.scheduled_short_id)
                    .zip(r.scheduled_name)
                    .map(|((id, short_id), name)| (id, short_id, name)),
                parameters: r.parameters,
                target: r.target,
                site_name: r.site_name,
                company_name: r.company_name,
                group_name: r.group_name,
                expires_at: r.expires_at,
                created_at: r.created_at,
                finished_at: r.finished_at,
                counts: RunCounts {
                    queued: r.queued,
                    sent: r.sent,
                    running: r.running,
                    succeeded: r.succeeded,
                    failed: r.failed,
                    timed_out: r.timed_out,
                    cancelled: r.cancelled,
                    expired: r.expired,
                    skipped: r.skipped,
                },
            })
        })
        .collect::<Result<Vec<Job>, Error>>()
    };
}

/// How the runs of a job went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Went {
    /// At least one failed or timed out.
    AnyFailed,
    AllSucceeded,
    Unfinished,
}

#[derive(Debug, Clone)]
pub struct ListQuery<'a> {
    pub only: Option<&'a [CompanyId]>,
    /// Words that must each appear in the task's name, who started it, or the
    /// name of a device.
    pub search: &'a str,
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
    pub task: Option<TaskId>,
    pub user: Option<UserId>,
    pub scheduled_task: Option<ScheduledTaskId>,
    /// Started by a schedule, or by hand.
    pub scheduled: Option<bool>,
    pub company: Option<CompanyId>,
    pub site: Option<SiteId>,
    pub went: Option<Went>,
    pub kind: Option<TaskKind>,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct ListPage {
    pub jobs: Vec<Job>,
    pub matching: i64,
}

/// A page of the task history, the newest first.
pub async fn list(conn: &mut PgConnection, q: &ListQuery<'_>) -> Result<ListPage, Error> {
    let only = uuids(q.only);
    let words = patterns(q.search);
    let went = q.went.map(|w| match w {
        Went::AnyFailed => "any_failed",
        Went::AllSucceeded => "all_succeeded",
        Went::Unfinished => "unfinished",
    });
    // The ids first: names and counts only for the page.
    let ids = sqlx::query!(
        r#"select j.id, count(*) over () as "matching!"
           from rmm_jobs j join rmm_task_versions v on v.id = j.version_id
           where exists (select 1 from rmm_job_runs r
                         where r.job_id = j.id and ($1::uuid[] is null or r.company_id = any($1))
                           and ($2::uuid is null or r.company_id = $2)
                           and ($3::uuid is null or r.site_id = $3))
             and ($4::timestamptz is null or j.created_at >= $4)
             and ($5::timestamptz is null or j.created_at < $5)
             and ($6::uuid is null or j.task_id = $6)
             and ($7::uuid is null or (j.started_by = $7 and j.scheduled_task_id is null))
             and ($8::uuid is null or j.scheduled_task_id = $8)
             and ($9::boolean is null or (j.scheduled_task_id is not null) = $9)
             and ($10::text is null or v.kind = $10)
             and case $11::text
                     when 'any_failed' then exists (
                         select 1 from rmm_job_runs r
                         where r.job_id = j.id and r.status in ('failed', 'timed_out')
                           and ($1::uuid[] is null or r.company_id = any($1)))
                     when 'all_succeeded' then not exists (
                         select 1 from rmm_job_runs r
                         where r.job_id = j.id and r.status <> 'succeeded'
                           and ($1::uuid[] is null or r.company_id = any($1)))
                     when 'unfinished' then exists (
                         select 1 from rmm_job_runs r
                         where r.job_id = j.id and r.status in ('queued', 'sent', 'running')
                           and ($1::uuid[] is null or r.company_id = any($1)))
                     else true
                 end
             and not exists (
                 select 1 from unnest($12::text[]) w
                 where not (v.name ilike w
                     or exists (select 1 from users u
                                where u.id = j.started_by and j.scheduled_task_id is null
                                  and u.first_name || ' ' || u.last_name ilike w)
                     or exists (select 1 from rmm_scheduled_tasks s
                                where s.id = j.scheduled_task_id and s.name ilike w)
                     or exists (select 1 from rmm_job_runs r join rmm_devices d on d.id = r.device_id
                                where r.job_id = j.id
                                  and ($1::uuid[] is null or r.company_id = any($1))
                                  and (d.name ilike w or d.friendly_name ilike w))))
           order by j.created_at desc, j.id desc offset $13 limit $14"#,
        only.as_deref(),
        q.company.map(|c| c.as_uuid()),
        q.site.map(|s| s.as_uuid()),
        q.from,
        q.to,
        q.task.map(|t| t.as_uuid()),
        q.user.map(|u| u.as_uuid()),
        q.scheduled_task.map(|s| s.as_uuid()),
        q.scheduled,
        q.kind.map(TaskKind::as_str),
        went,
        &words,
        q.offset,
        q.limit,
    )
    .fetch_all(&mut *conn)
    .await?;
    let matching = ids.first().map_or(0, |r| r.matching);
    let ids: Vec<Uuid> = ids.into_iter().map(|r| r.id).collect();
    let jobs = jobs!(
        conn,
        "where j.id = any($2) order by j.created_at desc, j.id desc",
        only.as_deref(),
        &ids
    )?;
    Ok(ListPage { jobs, matching })
}

/// One job, if it has a run its reader may see.
pub async fn get<'e>(
    ex: impl PgExecutor<'e>,
    id: JobId,
    only: Option<&[CompanyId]>,
) -> Result<Job, Error> {
    let only = uuids(only);
    jobs!(
        ex,
        "where j.id = $2 and exists (select 1 from rmm_job_runs r
            where r.job_id = j.id and ($1::uuid[] is null or r.company_id = any($1)))",
        only.as_deref(),
        id.as_uuid()
    )?
    .into_iter()
    .next()
    .ok_or(Error::NotFound)
}

pub async fn id_for_short_id<'e>(ex: impl PgExecutor<'e>, short_id: i64) -> Result<JobId, Error> {
    sqlx::query_scalar!("select id from rmm_jobs where short_id = $1", short_id)
        .fetch_optional(ex)
        .await?
        .map(JobId::from_uuid)
        .ok_or(Error::NotFound)
}

/// The people who started tasks with runs in these companies, by name.
pub async fn starters<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<&[CompanyId]>,
) -> Result<Vec<(UserId, String)>, Error> {
    let only = uuids(only);
    Ok(sqlx::query!(
        r#"select u.id, btrim(u.first_name || ' ' || u.last_name) as "name!" from users u
           where exists (select 1 from rmm_jobs j
                         where j.started_by = u.id and j.scheduled_task_id is null
                           and j.kind = 'task'
                           and ($1::uuid[] is null
                                or exists (select 1 from rmm_job_runs r
                                           where r.job_id = j.id and r.company_id = any($1))))
           order by lower(btrim(u.first_name || ' ' || u.last_name)), u.id"#,
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| (UserId::from_uuid(r.id), r.name))
    .collect())
}

/// Which of these companies a job has runs in.
pub async fn companies<'e>(
    ex: impl PgExecutor<'e>,
    job: JobId,
    only: Option<&[CompanyId]>,
) -> Result<Vec<CompanyId>, Error> {
    let only = uuids(only);
    Ok(sqlx::query_scalar!(
        "select distinct company_id from rmm_job_runs
         where job_id = $1 and ($2::uuid[] is null or company_id = any($2))",
        job.as_uuid(),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(CompanyId::from_uuid)
    .collect())
}

/// The devices, archived ones left out, on which a job failed or timed out,
/// with the companies they are in now.
pub async fn failed_devices<'e>(
    ex: impl PgExecutor<'e>,
    job: JobId,
    only: Option<&[CompanyId]>,
) -> Result<Vec<(DeviceId, CompanyId)>, Error> {
    let only = uuids(only);
    Ok(sqlx::query!(
        "select d.id, d.company_id from rmm_job_runs r join rmm_devices d on d.id = r.device_id
         where r.job_id = $1 and r.status in ('failed', 'timed_out') and d.archived_at is null
           and ($2::uuid[] is null or (r.company_id = any($2) and d.company_id = any($2)))
         order by d.id",
        job.as_uuid(),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        (
            DeviceId::from_uuid(r.id),
            CompanyId::from_uuid(r.company_id),
        )
    })
    .collect())
}

/// How many runs of these jobs have which status, for each company.
pub async fn counts<'e>(
    ex: impl PgExecutor<'e>,
    jobs: &[JobId],
) -> Result<HashMap<JobId, Vec<(CompanyId, RunStatus, i64)>>, Error> {
    let ids: Vec<Uuid> = jobs.iter().map(JobId::as_uuid).collect();
    let mut counts: HashMap<JobId, Vec<_>> = HashMap::new();
    for r in sqlx::query!(
        r#"select job_id, company_id, status, count(*) as "n!" from rmm_job_runs
           where job_id = any($1) group by 1, 2, 3"#,
        &ids
    )
    .fetch_all(ex)
    .await?
    {
        counts.entry(JobId::from_uuid(r.job_id)).or_default().push((
            CompanyId::from_uuid(r.company_id),
            r.status.parse().map_err(corrupt)?,
            r.n,
        ));
    }
    Ok(counts)
}

/// A run with the names of its job and device.
#[derive(Debug, Clone)]
pub struct Run {
    pub id: RunId,
    pub job_id: JobId,
    pub job_short_id: i64,
    pub task_id: TaskId,
    pub task_short_id: i64,
    pub task_name: String,
    pub kind: TaskKind,
    pub version_id: TaskVersionId,
    pub started_by: Option<String>,
    pub scheduled_name: Option<String>,
    pub device_id: DeviceId,
    pub device_short_id: i64,
    pub device_name: String,
    pub company_id: CompanyId,
    pub company_name: String,
    pub site_name: String,
    pub status: RunStatus,
    pub reason: String,
    pub exit_code: Option<i32>,
    pub created_at: OffsetDateTime,
    pub sent_at: Option<OffsetDateTime>,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    pub cancel_requested: bool,
    pub output_bytes: i64,
    pub stored_bytes: i64,
    pub output_removed: bool,
    pub rows: Value,
}

macro_rules! runs {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select r.id, r.job_id, j.short_id as job_short_id, t.id as task_id,
                      t.short_id as task_short_id, v.name as task_name, v.kind, v.id as version_id,
                      (select btrim(u.first_name || ' ' || u.last_name) from users u
                       where u.id = j.started_by) as starter,
                      (select s.name from rmm_scheduled_tasks s
                       where s.id = j.scheduled_task_id) as scheduled_name,
                      r.device_id, d.short_id as device_short_id, d.friendly_name as device_name,
                      r.company_id, c.name as company_name, s.name as site_name, r.status,
                      r.reason, r.exit_code, r.created_at, r.sent_at, r.started_at, r.finished_at,
                      r.cancel_requested, r.output_bytes, r.stored_bytes, r.output_removed, r.rows
               from rmm_job_runs r
               join rmm_jobs j on j.id = r.job_id
               join rmm_tasks t on t.id = j.task_id
               join rmm_task_versions v on v.id = j.version_id
               join rmm_devices d on d.id = r.device_id
               join companies c on c.id = r.company_id
               join company_sites s on s.id = r.site_id "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Run {
                id: RunId::from_uuid(r.id),
                job_id: JobId::from_uuid(r.job_id),
                job_short_id: r.job_short_id,
                task_id: TaskId::from_uuid(r.task_id),
                task_short_id: r.task_short_id,
                task_name: r.task_name,
                kind: r.kind.parse().map_err(corrupt)?,
                version_id: TaskVersionId::from_uuid(r.version_id),
                started_by: r.starter,
                scheduled_name: r.scheduled_name,
                device_id: DeviceId::from_uuid(r.device_id),
                device_short_id: r.device_short_id,
                device_name: r.device_name,
                company_id: CompanyId::from_uuid(r.company_id),
                company_name: r.company_name,
                site_name: r.site_name,
                status: r.status.parse().map_err(corrupt)?,
                reason: r.reason,
                exit_code: r.exit_code,
                created_at: r.created_at,
                sent_at: r.sent_at,
                started_at: r.started_at,
                finished_at: r.finished_at,
                cancel_requested: r.cancel_requested,
                output_bytes: r.output_bytes,
                stored_bytes: r.stored_bytes,
                output_removed: r.output_removed,
                rows: r.rows,
            })
        })
        .collect::<Result<Vec<Run>, Error>>()
    };
}

/// A job's runs on devices of these companies, by the device's name.
pub async fn runs<'e>(
    ex: impl PgExecutor<'e>,
    job: JobId,
    only: Option<&[CompanyId]>,
) -> Result<Vec<Run>, Error> {
    let only = uuids(only);
    runs!(
        ex,
        "where r.job_id = $1 and ($2::uuid[] is null or r.company_id = any($2))
         order by lower(d.friendly_name), d.id",
        job.as_uuid(),
        only.as_deref(),
    )
}

/// A device's runs in these companies, the newest first.
pub async fn runs_of_device<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    only: Option<&[CompanyId]>,
    offset: i64,
    limit: i64,
) -> Result<Vec<Run>, Error> {
    let only = uuids(only);
    runs!(
        ex,
        "where r.device_id = $1 and ($2::uuid[] is null or r.company_id = any($2))
         order by r.created_at desc, r.id desc offset $3 limit $4",
        device.as_uuid(),
        only.as_deref(),
        offset,
        limit,
    )
}

pub async fn run<'e>(ex: impl PgExecutor<'e>, id: RunId) -> Result<Run, Error> {
    runs!(ex, "where r.id = $1", id.as_uuid())?
        .into_iter()
        .next()
        .ok_or(Error::NotFound)
}

/// A run of a job that is not a task's: something a person had a device do
/// about its updates.
#[derive(Debug, Clone)]
pub struct Order {
    pub run: RunId,
    pub job: JobId,
    pub job_short_id: i64,
    pub device: DeviceId,
    pub device_name: String,
    /// Where the device was then.
    pub company: CompanyId,
    pub what: What,
    pub started_by: Option<String>,
    pub status: RunStatus,
    pub reason: String,
    pub cancel_requested: bool,
    pub created_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

macro_rules! orders {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select r.id, r.job_id, j.short_id, r.device_id, d.friendly_name, r.company_id,
                      j.kind, j.updates, j.delay_seconds, r.status, r.reason, r.cancel_requested,
                      r.created_at, r.finished_at,
                      (select btrim(u.first_name || ' ' || u.last_name) from users u
                       where u.id = j.started_by) as starter
               from rmm_job_runs r
               join rmm_jobs j on j.id = r.job_id
               join rmm_devices d on d.id = r.device_id
               where j.kind <> 'task' and "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Order {
                run: RunId::from_uuid(r.id),
                job: JobId::from_uuid(r.job_id),
                job_short_id: r.short_id,
                device: DeviceId::from_uuid(r.device_id),
                device_name: r.friendly_name,
                company: CompanyId::from_uuid(r.company_id),
                what: What::read(&r.kind, None, None, r.updates, r.delay_seconds)?,
                started_by: r.starter,
                status: r.status.parse().map_err(corrupt)?,
                reason: r.reason,
                cancel_requested: r.cancel_requested,
                created_at: r.created_at,
                finished_at: r.finished_at,
            })
        })
        .collect::<Result<Vec<Order>, Error>>()
    };
}

/// The latest orders of a device in these companies, the newest first.
pub async fn orders_of_device<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    only: Option<&[CompanyId]>,
    limit: i64,
) -> Result<Vec<Order>, Error> {
    let only = uuids(only);
    orders!(
        ex,
        "r.device_id = $1 and ($2::uuid[] is null or r.company_id = any($2))
         order by r.created_at desc, r.id desc limit $3",
        device.as_uuid(),
        only.as_deref(),
        limit,
    )
}

pub async fn order<'e>(ex: impl PgExecutor<'e>, id: RunId) -> Result<Order, Error> {
    orders!(ex, "r.id = $1", id.as_uuid())?
        .into_iter()
        .next()
        .ok_or(Error::NotFound)
}

/// A piece of what a run printed.
#[derive(Debug, Clone)]
pub struct Output {
    pub position: i64,
    pub row_id: String,
    pub text: String,
}

/// What is stored of a run's output from this position on.
pub async fn output<'e>(
    ex: impl PgExecutor<'e>,
    run: RunId,
    from: i64,
) -> Result<Vec<Output>, Error> {
    Ok(sqlx::query_as!(
        Output,
        "select position, row_id, text from rmm_job_run_output
         where run_id = $1 and position >= $2 order by position",
        run.as_uuid(),
        from,
    )
    .fetch_all(ex)
    .await?)
}

/// Removes the output of up to 500 runs that ended more than `days` days
/// ago; how many it were.
pub async fn remove_output(conn: &mut PgConnection, days: u16) -> Result<usize, Error> {
    let runs = sqlx::query_scalar!(
        "update rmm_job_runs set stored_bytes = 0, output_removed = true
         where id in (select id from rmm_job_runs
                      where stored_bytes > 0 and finished_at < now() - make_interval(days => $1)
                      order by finished_at limit 500)
         returning id",
        i32::from(days)
    )
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query!(
        "delete from rmm_job_run_output where run_id = any($1)",
        &runs
    )
    .execute(conn)
    .await?;
    Ok(runs.len())
}

/// Seals secrets anew: see `rotation`.
pub(crate) async fn reseal(
    conn: &mut PgConnection,
    reseal: impl Fn(Uuid, &[u8]) -> Result<Vec<u8>, Error>,
) -> Result<u64, Error> {
    let mut count = 0;
    for r in sqlx::query!("select id, secrets from rmm_jobs where secrets is not null for update")
        .fetch_all(&mut *conn)
        .await?
    {
        let sealed = reseal(r.id, &r.secrets.unwrap_or_default())?;
        sqlx::query!(
            "update rmm_jobs set secrets = $2 where id = $1",
            r.id,
            sealed
        )
        .execute(&mut *conn)
        .await?;
        count += 1;
    }
    for r in sqlx::query!(
        "select id, secrets from rmm_scheduled_tasks where secrets is not null for update"
    )
    .fetch_all(&mut *conn)
    .await?
    {
        let sealed = reseal(r.id, &r.secrets.unwrap_or_default())?;
        sqlx::query!(
            "update rmm_scheduled_tasks set secrets = $2 where id = $1",
            r.id,
            sealed
        )
        .execute(&mut *conn)
        .await?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{NewUser, Role, TaskContent, TaskInput};
    use serde_json::json;
    use sqlx::PgPool;
    use task::{Shell, System};

    use super::*;
    use crate::enrollment::tests as enrollment;

    struct Bed {
        devices: Vec<Candidate>,
        job: JobId,
        runs: Vec<Run>,
    }

    async fn job(conn: &mut PgConnection, minutes: i64) -> Bed {
        let (company, site) = enrollment::site(conn, "Acme", "HQ").await;
        for n in 1..=2 {
            let facts = enrollment::facts(&format!("ws-{n}"));
            let device = enrollment::enroll(conn, company, site, n, &facts).await;
            crate::command_keys::trusted(&mut *conn, device, &[7; 32])
                .await
                .unwrap();
        }
        let user = NewUser::new("a@example.com", "Ann", "Lee", Role::Admin).unwrap();
        let user = crate::users::create(conn, &user, "hash").await.unwrap().id;
        let content = TaskContent::Script(Shell::Bash, "true".into());
        let input = TaskInput::new("Tidy", "", &[System::Linux], 60, content).unwrap();
        let task = crate::tasks::create(conn, &input, user).await.unwrap();
        assert_eq!(task.input, input);
        let devices = candidates(&mut *conn, &Target::Company(company))
            .await
            .unwrap();
        assert!(devices.iter().all(|d| d.scripts && d.policy == "Default"));
        let id = JobId::new();
        let new = NewJob {
            id,
            what: What::Task {
                task: task.task_id,
                version: task.id,
            },
            started_by: Some(user),
            scheduled: None,
            parameters: json!([]),
            secrets: Some(vec![1]),
            target: &Target::Company(company),
            expires_at: OffsetDateTime::now_utc() + time::Duration::minutes(minutes),
        };
        let runs: Vec<NewRun> = devices
            .iter()
            .map(|d| NewRun {
                device: d.device,
                company: d.company,
                site: d.site,
                status: RunStatus::Queued,
                reason: String::new(),
            })
            .collect();
        create(conn, &new, &runs).await.unwrap();
        let runs = super::runs(&mut *conn, id, None).await.unwrap();
        Bed {
            devices,
            job: id,
            runs,
        }
    }

    async fn say(
        conn: &mut PgConnection,
        device: DeviceId,
        run: RunId,
        status: RunStatus,
    ) -> Vec<Changed> {
        let now = Some(OffsetDateTime::now_utc());
        let r = Report {
            status: Some(status),
            started_at: now.filter(|_| status == RunStatus::Running),
            finished_at: now.filter(|_| status.is_over()),
            output: vec![(0, String::new(), "hello".into())],
            output_bytes: 5,
            ..Report::default()
        };
        report(conn, &BTreeMap::from([((device, run), r)]))
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_run_only_goes_forward_and_ends_its_job(pool: PgPool) {
        use RunStatus::{Failed, Running, Sent, Succeeded};
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let bed = job(conn, 5).await;
        let (a, b) = (&bed.runs[0], &bed.runs[1]);
        assert_eq!(
            pending(&mut *conn, &[7; 32], None, None)
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            pending(&mut *conn, &[8; 32], None, None)
                .await
                .unwrap()
                .is_empty(),
            "for devices that trust another key"
        );

        // Another device's run is none of its business.
        assert!(say(conn, b.device_id, a.id, Succeeded).await.is_empty());
        for (status, news) in [
            (Sent, 1),
            (Sent, 0),
            (Running, 1),
            (Sent, 0),
            (Succeeded, 1),
            (Failed, 0),
            (Running, 0),
        ] {
            let changed = say(conn, a.device_id, a.id, status).await;
            assert_eq!(changed.len(), news, "{status}");
        }
        let secrets = async |conn: &mut PgConnection| -> Option<Vec<u8>> {
            sqlx::query_scalar("select secrets from rmm_jobs")
                .fetch_one(conn)
                .await
                .unwrap()
        };
        assert!(secrets(conn).await.is_some());
        assert_eq!(
            get(&mut *conn, bed.job, None).await.unwrap().finished_at,
            None
        );
        // It ended before the server heard that it began.
        say(conn, b.device_id, b.id, Failed).await;
        let done = get(&mut *conn, bed.job, None).await.unwrap();
        assert!(done.finished_at.is_some());
        assert_eq!((done.counts.succeeded, done.counts.failed), (1, 1));
        assert_eq!(done.started_by.unwrap().1, "Ann Lee");
        assert_eq!(secrets(conn).await, None);

        let out = output(&mut *conn, a.id, 0).await.unwrap();
        assert_eq!(out.len(), 1, "stored once");
        assert_eq!(run(&mut *conn, a.id).await.unwrap().output_bytes, 5);
        sqlx::query("update rmm_job_runs set finished_at = now() - interval '91 days'")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert_eq!(remove_output(conn, 90).await.unwrap(), 2);
        assert!(output(&mut *conn, a.id, 0).await.unwrap().is_empty());
        assert!(run(&mut *conn, a.id).await.unwrap().output_removed);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn waiting_runs_are_cancelled_at_once_and_others_when_the_device_says_so(pool: PgPool) {
        use RunStatus::{Cancelled, Running, Sent};
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let bed = job(conn, 5).await;
        let (a, b) = (&bed.runs[0], &bed.runs[1]);
        say(conn, a.device_id, a.id, Running).await;
        assert!(
            cancel(conn, Stop::Job(bed.job), Some(&[]), "")
                .await
                .unwrap()
                .is_empty()
        );
        let stopped = cancel(conn, Stop::Job(bed.job), None, "by hand")
            .await
            .unwrap();
        assert_eq!(stopped.len(), 2);
        let of = |id: RunId| stopped.iter().find(|c| c.run.run == id).unwrap();
        assert!(of(a.id).stop && of(a.id).status == Running);
        assert!(!of(b.id).stop && of(b.id).status == Cancelled);
        assert_eq!(to_cancel(&mut *conn, a.device_id).await.unwrap(), [a.id]);
        // The other had reached its device after all, which must be told.
        let changed = say(conn, b.device_id, b.id, Sent).await;
        assert!(changed[0].stop);
        say(conn, a.device_id, a.id, Cancelled).await;
        say(conn, b.device_id, b.id, Cancelled).await;
        let done = get(&mut *conn, bed.job, None).await.unwrap();
        assert!(done.finished_at.is_some());
        assert_eq!(done.counts.cancelled, 2);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_job_expires_and_is_found_by_its_filters(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let bed = job(conn, -1).await;
        assert!(
            pending(&mut *conn, &[7; 32], None, None)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(expire(conn).await.unwrap().len(), 2);
        let done = get(&mut *conn, bed.job, None).await.unwrap();
        assert_eq!(done.counts.expired, 2);
        let company = bed.devices[0].company;
        let q = ListQuery {
            only: None,
            search: "",
            from: None,
            to: None,
            task: None,
            user: None,
            scheduled_task: None,
            scheduled: None,
            company: None,
            site: None,
            went: None,
            kind: None,
            offset: 0,
            limit: 10,
        };
        let now = OffsetDateTime::now_utc();
        for (q, found) in [
            (q.clone(), 1),
            (
                ListQuery {
                    only: Some(&[]),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    only: Some(&[company]),
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    search: "tidy ann WS-1",
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    search: "tidy bob",
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    from: Some(now - time::Duration::HOUR),
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    to: Some(now - time::Duration::HOUR),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    scheduled: Some(true),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    scheduled: Some(false),
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    company: Some(company),
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    site: Some(SiteId::new()),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    went: Some(Went::AnyFailed),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    went: Some(Went::AllSucceeded),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    went: Some(Went::Unfinished),
                    ..q
                },
                0,
            ),
            (
                ListQuery {
                    kind: Some(TaskKind::Bash),
                    ..q
                },
                1,
            ),
            (
                ListQuery {
                    kind: Some(TaskKind::Editor),
                    ..q
                },
                0,
            ),
        ] {
            let page = list(conn, &q).await.unwrap();
            assert_eq!(
                (page.jobs.len(), page.matching),
                (found, i64::try_from(found).unwrap()),
                "{q:?}"
            );
        }
    }
}
