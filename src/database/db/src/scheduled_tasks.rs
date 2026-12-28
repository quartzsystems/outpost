// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Scheduled tasks, and each time one was due.

use std::collections::HashMap;

use model::{
    CompanyId, DeviceGroupId, DeviceId, JobId, OffsetDateTime, ScheduledTaskId, SiteId, Target,
    TaskId, TaskVersionId, UserId,
};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

/// How the latest job of a scheduled task ended, or that it has not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastJob {
    pub id: JobId,
    pub short_id: i64,
    pub finished: bool,
    pub any_failed: bool,
}

#[derive(Debug, Clone)]
pub struct ScheduledTask {
    pub id: ScheduledTaskId,
    pub short_id: i64,
    pub name: String,
    pub task_id: TaskId,
    pub task_short_id: i64,
    pub task_name: String,
    /// The pinned version and its number; `None` for the latest.
    pub version: Option<(TaskVersionId, i32)>,
    pub parameters: Value,
    pub secrets: Option<Vec<u8>>,
    pub target: Target,
    pub site_name: Option<String>,
    pub company_name: Option<String>,
    pub group_name: Option<String>,
    /// Seconds a run waits for its device; `None` for not at all.
    pub wait: Option<u32>,
    pub schedule: Value,
    pub time_zone: String,
    pub next_at: Option<OffsetDateTime>,
    pub last_at: Option<OffsetDateTime>,
    pub paused: bool,
    pub pause_reason: Option<String>,
    pub finished_at: Option<OffsetDateTime>,
    pub saved_by: UserId,
    pub saved_by_name: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub last_job: Option<LastJob>,
}

/// What of a scheduled task its editor decides.
#[derive(Debug, Clone)]
pub struct Input {
    pub name: String,
    pub task_id: TaskId,
    pub version: Option<TaskVersionId>,
    pub parameters: Value,
    /// Sealed with the scheduled task's id.
    pub secrets: Option<Vec<u8>>,
    pub target: Target,
    pub wait: Option<u32>,
    pub schedule: Value,
    pub time_zone: String,
    pub next_at: Option<OffsetDateTime>,
}

fn corrupt(e: impl std::fmt::Display) -> Error {
    Error::Corrupt(e.to_string())
}

macro_rules! entries {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select e.id, e.short_id, e.name, e.task_id, t.short_id as task_short_id,
                      v.name as task_name, e.version_id,
                      (select p.number from rmm_task_versions p where p.id = e.version_id)
                          as version_number,
                      e.parameters, e.secrets, e.target, e.device_ids, e.site_id, e.company_id,
                      e.group_id,
                      (select s.name from company_sites s where s.id = e.site_id) as site_name,
                      (select c.name from companies c where c.id = e.company_id) as company_name,
                      (select g.name from rmm_groups g where g.id = e.group_id) as group_name,
                      e.wait_seconds, e.schedule, e.time_zone, e.next_at, e.last_at, e.paused,
                      e.pause_reason, e.finished_at, e.saved_by,
                      btrim(u.first_name || ' ' || u.last_name) as "saved_by_name!",
                      e.created_at, e.updated_at,
                      j.id as "job_id?", j.short_id as "job_short_id?",
                      j.finished_at is not null as "job_finished!",
                      exists (select 1 from rmm_job_runs r
                              where r.job_id = j.id and r.status in ('failed', 'timed_out'))
                          as "job_failed!"
               from rmm_scheduled_tasks e
               join rmm_tasks t on t.id = e.task_id
               join rmm_task_versions v on v.task_id = t.id and v.number = t.version
               join users u on u.id = e.saved_by
               left join lateral (select j.id, j.short_id, j.finished_at from rmm_jobs j
                                  where j.scheduled_task_id = e.id
                                  order by j.created_at desc limit 1) j on true
               where e.archived_at is null "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            let target = match (r.target.as_str(), r.site_id.or(r.company_id).or(r.group_id)) {
                ("devices", _) => {
                    Target::Devices(r.device_ids.into_iter().map(DeviceId::from_uuid).collect())
                }
                ("site", Some(id)) => Target::Site(SiteId::from_uuid(id)),
                ("company", Some(id)) => Target::Company(CompanyId::from_uuid(id)),
                ("group", Some(id)) => Target::Group(DeviceGroupId::from_uuid(id)),
                ("all", _) => Target::All,
                (other, _) => return Err(corrupt(format_args!("target {other}"))),
            };
            Ok(ScheduledTask {
                id: ScheduledTaskId::from_uuid(r.id),
                short_id: r.short_id,
                name: r.name,
                task_id: TaskId::from_uuid(r.task_id),
                task_short_id: r.task_short_id,
                task_name: r.task_name,
                version: r
                    .version_id
                    .map(TaskVersionId::from_uuid)
                    .zip(r.version_number),
                parameters: r.parameters,
                secrets: r.secrets,
                target,
                site_name: r.site_name,
                company_name: r.company_name,
                group_name: r.group_name,
                wait: r.wait_seconds.map(i32::unsigned_abs),
                schedule: r.schedule,
                time_zone: r.time_zone,
                next_at: r.next_at,
                last_at: r.last_at,
                paused: r.paused,
                pause_reason: r.pause_reason,
                finished_at: r.finished_at,
                saved_by: UserId::from_uuid(r.saved_by),
                saved_by_name: r.saved_by_name,
                created_at: r.created_at,
                updated_at: r.updated_at,
                last_job: r.job_id.zip(r.job_short_id).map(|(id, short_id)| LastJob {
                    id: JobId::from_uuid(id),
                    short_id,
                    finished: r.job_finished,
                    any_failed: r.job_failed,
                }),
            })
        })
        .collect::<Result<Vec<ScheduledTask>, Error>>()
    };
}

/// Every one, by name.
pub async fn list<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<ScheduledTask>, Error> {
    entries!(ex, "order by lower(e.name), e.id")
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: ScheduledTaskId) -> Result<ScheduledTask, Error> {
    entries!(ex, "and e.id = $1", id.as_uuid())?
        .into_iter()
        .next()
        .ok_or(Error::NotFound)
}

pub async fn get_for_update(
    conn: &mut PgConnection,
    id: ScheduledTaskId,
) -> Result<ScheduledTask, Error> {
    sqlx::query_scalar!(
        "select id from rmm_scheduled_tasks where id = $1 and archived_at is null for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    get(conn, id).await
}

pub async fn id_for_short_id<'e>(
    ex: impl PgExecutor<'e>,
    short_id: i64,
) -> Result<ScheduledTaskId, Error> {
    sqlx::query_scalar!(
        "select id from rmm_scheduled_tasks where short_id = $1 and archived_at is null",
        short_id
    )
    .fetch_optional(ex)
    .await?
    .map(ScheduledTaskId::from_uuid)
    .ok_or(Error::NotFound)
}

/// Stores a new one, or a changed one, which then is neither paused nor
/// finished.
pub async fn save(
    conn: &mut PgConnection,
    id: ScheduledTaskId,
    input: &Input,
    by: UserId,
) -> Result<ScheduledTask, Error> {
    let (mut devices, mut site, mut company, mut group) = (Vec::new(), None, None, None);
    match &input.target {
        Target::Devices(ids) => devices = ids.iter().map(DeviceId::as_uuid).collect::<Vec<Uuid>>(),
        Target::Site(id) => site = Some(id.as_uuid()),
        Target::Company(id) => company = Some(id.as_uuid()),
        Target::Group(id) => group = Some(id.as_uuid()),
        Target::All => {}
    }
    sqlx::query!(
        "insert into rmm_scheduled_tasks (id, name, task_id, version_id, parameters, secrets,
             target, device_ids, site_id, company_id, wait_seconds, schedule, time_zone, next_at,
             saved_by, group_id)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
         on conflict (id) do update set
             name = excluded.name, task_id = excluded.task_id, version_id = excluded.version_id,
             parameters = excluded.parameters, secrets = excluded.secrets,
             target = excluded.target, device_ids = excluded.device_ids,
             site_id = excluded.site_id, company_id = excluded.company_id,
             wait_seconds = excluded.wait_seconds, schedule = excluded.schedule,
             time_zone = excluded.time_zone, next_at = excluded.next_at,
             saved_by = excluded.saved_by, group_id = excluded.group_id, paused = false, pause_reason = null,
             finished_at = null",
        id.as_uuid(),
        input.name,
        input.task_id.as_uuid(),
        input.version.map(|v| v.as_uuid()),
        input.parameters,
        input.secrets,
        input.target.kind(),
        &devices,
        site,
        company,
        input.wait.map(u32::cast_signed),
        input.schedule,
        input.time_zone,
        input.next_at,
        by.as_uuid(),
        group,
    )
    .execute(&mut *conn)
    .await?;
    get(conn, id).await
}

/// Pauses one; `reason` if it was not a person.
pub async fn pause<'e>(
    ex: impl PgExecutor<'e>,
    id: ScheduledTaskId,
    reason: Option<&str>,
) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_scheduled_tasks set paused = true, pause_reason = $2, next_at = null
         where id = $1",
        id.as_uuid(),
        reason,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Lets one go on, with the permissions of whoever says so.
pub async fn resume<'e>(
    ex: impl PgExecutor<'e>,
    id: ScheduledTaskId,
    next_at: OffsetDateTime,
    by: UserId,
) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_scheduled_tasks
         set paused = false, pause_reason = null, next_at = $2, saved_by = $3 where id = $1",
        id.as_uuid(),
        next_at,
        by.as_uuid(),
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Deletes one, and its secrets; what it started stays.
pub async fn archive<'e>(ex: impl PgExecutor<'e>, id: ScheduledTaskId) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_scheduled_tasks set archived_at = now(), secrets = null, next_at = null
         where id = $1",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Takes one that is due, if there is any: locked until the transaction
/// ends, and passed over by everybody else meanwhile.
pub async fn claim(conn: &mut PgConnection) -> Result<Option<ScheduledTask>, Error> {
    let id = sqlx::query_scalar!(
        "select id from rmm_scheduled_tasks
         where next_at <= now() and not paused and archived_at is null
         order by next_at limit 1 for update skip locked"
    )
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => get(conn, ScheduledTaskId::from_uuid(id)).await.map(Some),
        None => Ok(None),
    }
}

/// When the next one is due.
pub async fn next_due<'e>(ex: impl PgExecutor<'e>) -> Result<Option<OffsetDateTime>, Error> {
    Ok(sqlx::query_scalar!(
        "select min(next_at) from rmm_scheduled_tasks
         where next_at is not null and not paused and archived_at is null"
    )
    .fetch_one(ex)
    .await?)
}

/// Whether a job it started before has not ended.
pub async fn is_busy<'e>(ex: impl PgExecutor<'e>, id: ScheduledTaskId) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"select exists (select 1 from rmm_jobs
                          where scheduled_task_id = $1 and finished_at is null) as "busy!""#,
        id.as_uuid()
    )
    .fetch_one(ex)
    .await?)
}

/// Notes what came of its being due, and when it is next. With none it is
/// finished, and its secrets are gone.
pub async fn fired(
    conn: &mut PgConnection,
    entry: &ScheduledTask,
    job: Option<JobId>,
    reason: &str,
    next_at: Option<OffsetDateTime>,
) -> Result<(), Error> {
    sqlx::query!(
        "insert into rmm_scheduled_firings (id, scheduled_task_id, due_at, job_id, reason)
         values ($1, $2, coalesce($3, now()), $4, $5)",
        Uuid::now_v7(),
        entry.id.as_uuid(),
        entry.next_at,
        job.map(|j| j.as_uuid()),
        reason,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_scheduled_tasks set last_at = now(), next_at = $2,
             finished_at = case when $2::timestamptz is null then now() end,
             secrets = case when $2::timestamptz is not null then secrets end
         where id = $1",
        entry.id.as_uuid(),
        next_at,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// One time a scheduled task was due.
#[derive(Debug, Clone)]
pub struct Firing {
    pub id: Uuid,
    pub due_at: OffsetDateTime,
    pub fired_at: OffsetDateTime,
    /// `None` if it was skipped.
    pub job: Option<LastJob>,
    pub reason: String,
}

/// The latest 200, the newest first.
pub async fn firings<'e>(
    ex: impl PgExecutor<'e>,
    id: ScheduledTaskId,
) -> Result<Vec<Firing>, Error> {
    Ok(sqlx::query!(
        r#"select f.id, f.due_at, f.fired_at, f.reason, j.id as "job_id?",
                  j.short_id as "job_short_id?", j.finished_at is not null as "job_finished!",
                  exists (select 1 from rmm_job_runs r
                          where r.job_id = j.id and r.status in ('failed', 'timed_out'))
                      as "job_failed!"
           from rmm_scheduled_firings f left join rmm_jobs j on j.id = f.job_id
           where f.scheduled_task_id = $1 order by f.fired_at desc limit 200"#,
        id.as_uuid()
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Firing {
        id: r.id,
        due_at: r.due_at,
        fired_at: r.fired_at,
        job: r.job_id.zip(r.job_short_id).map(|(id, short_id)| LastJob {
            id: JobId::from_uuid(id),
            short_id,
            finished: r.job_finished,
            any_failed: r.job_failed,
        }),
        reason: r.reason,
    })
    .collect())
}

/// The companies a target reaches into: what its user must have access to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// All there are, and will be.
    Everywhere,
    /// None if the target is gone.
    Companies(Vec<CompanyId>),
}

/// Where a target reaches now. A group reaches wherever its scope lets it,
/// whoever is in it at the moment.
pub async fn reach<'e>(ex: impl PgExecutor<'e>, target: &Target) -> Result<Reach, Error> {
    let (mut devices, mut site, mut company, mut group) = (Vec::new(), None, None, None);
    match target {
        Target::Devices(ids) => devices = ids.iter().map(DeviceId::as_uuid).collect::<Vec<Uuid>>(),
        Target::Site(id) => site = Some(id.as_uuid()),
        Target::Company(id) => company = Some(id.as_uuid()),
        Target::Group(id) => group = Some(id.as_uuid()),
        Target::All => return Ok(Reach::Everywhere),
    }
    let mut found = Vec::new();
    for r in sqlx::query!(
        r#"select company_id as id from rmm_devices where id = any($1)
           union select company_id from company_sites where id = $2 and archived_at is null
           union select id from companies where id = $3 and archived_at is null
           union select coalesce(g.company_id, s.company_id) from rmm_groups g
                 left join company_sites s on s.id = g.site_id
                 where g.id = $4 and g.archived_at is null"#,
        &devices,
        site,
        company,
        group,
    )
    .fetch_all(ex)
    .await?
    {
        match r.id {
            Some(id) => found.push(CompanyId::from_uuid(id)),
            None => return Ok(Reach::Everywhere),
        }
    }
    Ok(Reach::Companies(found))
}

/// The same of every scheduled task, by its id.
pub async fn reaches<'e>(
    ex: impl PgExecutor<'e>,
) -> Result<HashMap<ScheduledTaskId, Reach>, Error> {
    let mut reaches = HashMap::new();
    for r in sqlx::query!(
        r#"select e.id, c.id as company from rmm_scheduled_tasks e
           cross join lateral (
               select d.company_id as id from rmm_devices d where d.id = any(e.device_ids)
               union select s.company_id from company_sites s
                     where s.id = e.site_id and s.archived_at is null
               union select c.id from companies c
                     where c.id = e.company_id and c.archived_at is null
               union select coalesce(g.company_id, s.company_id) from rmm_groups g
                     left join company_sites s on s.id = g.site_id
                     where g.id = e.group_id and g.archived_at is null
               union select null where e.target = 'all') c
           where e.archived_at is null"#
    )
    .fetch_all(ex)
    .await?
    {
        let reach = reaches
            .entry(ScheduledTaskId::from_uuid(r.id))
            .or_insert_with(|| Reach::Companies(Vec::new()));
        match (r.company, reach) {
            (Some(id), Reach::Companies(found)) => found.push(CompanyId::from_uuid(id)),
            (None, reach) => *reach = Reach::Everywhere,
            (Some(_), Reach::Everywhere) => {}
        }
    }
    Ok(reaches)
}
