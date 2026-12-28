// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tasks and their versions.

use model::{
    OffsetDateTime, TaskContent, TaskId, TaskInput, TaskKind, TaskVersion, TaskVersionId, UserId,
};
use sqlx::{PgConnection, PgExecutor};
use task::{Shell, System};

use crate::Error;

fn corrupt(e: impl std::fmt::Display) -> Error {
    Error::Corrupt(e.to_string())
}

/// A task in the list.
#[derive(Debug, Clone)]
pub struct TaskRow {
    pub id: TaskId,
    pub short_id: i64,
    pub version: i32,
    pub name: String,
    pub description: String,
    pub kind: TaskKind,
    pub systems: Vec<System>,
    pub timeout: u32,
    pub saved_by: Option<String>,
    pub saved_at: OffsetDateTime,
    /// When a job last ran it, on a device the reader may see.
    pub last_run_at: Option<OffsetDateTime>,
    /// Scheduled tasks that use it and are not finished.
    pub scheduled: i64,
}

fn systems(stored: &[String]) -> Result<Vec<System>, Error> {
    stored
        .iter()
        .map(|s| {
            System::ALL
                .into_iter()
                .find(|x| x.as_str() == s)
                .ok_or_else(|| corrupt(format_args!("system {s}")))
        })
        .collect()
}

fn seconds(stored: i32) -> u32 {
    stored.unsigned_abs()
}

/// Every task by name. `only` limits the runs that count to these companies.
pub async fn list<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<&[model::CompanyId]>,
) -> Result<Vec<TaskRow>, Error> {
    let only: Option<Vec<uuid::Uuid>> = only.map(|o| o.iter().map(|c| c.as_uuid()).collect());
    sqlx::query!(
        r#"select t.id, t.short_id, t.version, v.name, v.description, v.kind, v.systems,
                  v.timeout_seconds, v.saved_at,
                  (select btrim(u.first_name || ' ' || u.last_name) from users u
                   where u.id = v.saved_by) as saved_by,
                  (select max(j.created_at) from rmm_jobs j
                   where j.task_id = t.id
                     and ($1::uuid[] is null
                          or exists (select 1 from rmm_job_runs r
                                     where r.job_id = j.id and r.company_id = any($1))))
                      as last_run_at,
                  (select count(*) from rmm_scheduled_tasks s
                   where s.task_id = t.id and s.finished_at is null
                     and s.archived_at is null) as "scheduled!"
           from rmm_tasks t join rmm_task_versions v on v.task_id = t.id and v.number = t.version
           where t.archived_at is null
           order by lower(v.name), t.id"#,
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        Ok(TaskRow {
            id: TaskId::from_uuid(r.id),
            short_id: r.short_id,
            version: r.version,
            name: r.name,
            description: r.description,
            kind: r.kind.parse().map_err(corrupt)?,
            systems: systems(&r.systems)?,
            timeout: seconds(r.timeout_seconds),
            saved_by: r.saved_by,
            saved_at: r.saved_at,
            last_run_at: r.last_run_at,
            scheduled: r.scheduled,
        })
    })
    .collect()
}

pub async fn id_for_short_id<'e>(ex: impl PgExecutor<'e>, short_id: i64) -> Result<TaskId, Error> {
    sqlx::query_scalar!("select id from rmm_tasks where short_id = $1", short_id)
        .fetch_optional(ex)
        .await?
        .map(TaskId::from_uuid)
        .ok_or(Error::NotFound)
}

macro_rules! versions {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select v.id, v.task_id, t.short_id as task_short_id, v.number, v.name,
                      v.description, v.kind, v.systems, v.timeout_seconds, v.script, v.document,
                      v.restored_from, v.saved_at,
                      (select btrim(u.first_name || ' ' || u.last_name) from users u
                       where u.id = v.saved_by) as saved_by
               from rmm_task_versions v join rmm_tasks t on t.id = v.task_id "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            let kind: TaskKind = r.kind.parse().map_err(corrupt)?;
            let script = |shell| TaskContent::Script(shell, r.script.unwrap_or_default());
            let content = match kind {
                TaskKind::Bash => script(Shell::Bash),
                TaskKind::Batch => script(Shell::Batch),
                TaskKind::Powershell => script(Shell::Powershell),
                TaskKind::Editor => TaskContent::Editor(
                    serde_json::from_value(r.document.unwrap_or_default()).map_err(corrupt)?,
                ),
            };
            Ok(TaskVersion {
                id: TaskVersionId::from_uuid(r.id),
                task_id: TaskId::from_uuid(r.task_id),
                task_short_id: r.task_short_id,
                number: r.number,
                input: TaskInput {
                    name: r.name,
                    description: r.description,
                    systems: systems(&r.systems)?,
                    timeout: seconds(r.timeout_seconds),
                    content,
                },
                saved_by: r.saved_by,
                saved_at: r.saved_at,
                restored_from: r.restored_from,
            })
        })
        .collect::<Result<Vec<TaskVersion>, Error>>()
    };
}

fn one(found: Vec<TaskVersion>) -> Result<TaskVersion, Error> {
    found.into_iter().next().ok_or(Error::NotFound)
}

/// The latest version of a task that was not deleted.
pub async fn latest<'e>(ex: impl PgExecutor<'e>, id: TaskId) -> Result<TaskVersion, Error> {
    one(versions!(
        ex,
        "where t.id = $1 and v.number = t.version and t.archived_at is null",
        id.as_uuid()
    )?)
}

/// One version, also of a deleted task.
pub async fn version<'e>(
    ex: impl PgExecutor<'e>,
    id: TaskId,
    number: i32,
) -> Result<TaskVersion, Error> {
    one(versions!(
        ex,
        "where t.id = $1 and v.number = $2",
        id.as_uuid(),
        number
    )?)
}

pub async fn version_by_id<'e>(
    ex: impl PgExecutor<'e>,
    id: TaskVersionId,
) -> Result<TaskVersion, Error> {
    one(versions!(ex, "where v.id = $1", id.as_uuid())?)
}

/// These versions, in no order.
pub async fn versions_by_id<'e>(
    ex: impl PgExecutor<'e>,
    ids: &[TaskVersionId],
) -> Result<Vec<TaskVersion>, Error> {
    let ids: Vec<uuid::Uuid> = ids.iter().map(|i| i.as_uuid()).collect();
    versions!(ex, "where v.id = any($1)", &ids)
}

/// A task's versions without their content.
#[derive(Debug, Clone)]
pub struct VersionRow {
    pub id: TaskVersionId,
    pub number: i32,
    pub name: String,
    pub saved_by: Option<String>,
    pub saved_at: OffsetDateTime,
    pub restored_from: Option<i32>,
}

/// A task's versions, the latest first.
pub async fn versions<'e>(ex: impl PgExecutor<'e>, id: TaskId) -> Result<Vec<VersionRow>, Error> {
    Ok(sqlx::query!(
        r#"select v.id, v.number, v.name, v.restored_from, v.saved_at,
                  (select btrim(u.first_name || ' ' || u.last_name) from users u
                   where u.id = v.saved_by) as saved_by
           from rmm_task_versions v where v.task_id = $1 order by v.number desc"#,
        id.as_uuid(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| VersionRow {
        id: TaskVersionId::from_uuid(r.id),
        number: r.number,
        name: r.name,
        saved_by: r.saved_by,
        saved_at: r.saved_at,
        restored_from: r.restored_from,
    })
    .collect())
}

async fn add_version(
    conn: &mut PgConnection,
    id: TaskId,
    number: i32,
    input: &TaskInput,
    by: UserId,
    restored_from: Option<i32>,
) -> Result<TaskVersion, Error> {
    let version = TaskVersionId::new();
    let systems: Vec<String> = input
        .systems
        .iter()
        .map(|s| s.as_str().to_owned())
        .collect();
    let (script, document) = match &input.content {
        TaskContent::Script(_, script) => (Some(script), None),
        TaskContent::Editor(document) => {
            (None, Some(serde_json::to_value(document).map_err(corrupt)?))
        }
    };
    sqlx::query!(
        "insert into rmm_task_versions (id, task_id, number, name, description, kind, systems,
                                        timeout_seconds, script, document, restored_from, saved_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        version.as_uuid(),
        id.as_uuid(),
        number,
        input.name,
        input.description,
        input.content.kind().as_str(),
        &systems,
        input.timeout.cast_signed(),
        script,
        document,
        restored_from,
        by.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    version_by_id(conn, version).await
}

pub async fn create(
    conn: &mut PgConnection,
    input: &TaskInput,
    by: UserId,
) -> Result<TaskVersion, Error> {
    let id = TaskId::new();
    sqlx::query!(
        "insert into rmm_tasks (id, version) values ($1, 1)",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    add_version(conn, id, 1, input, by, None).await
}

/// Locks a task that was not deleted; its latest version.
pub async fn latest_for_update(conn: &mut PgConnection, id: TaskId) -> Result<TaskVersion, Error> {
    sqlx::query_scalar!(
        "select id from rmm_tasks where id = $1 and archived_at is null for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    latest(conn, id).await
}

/// Adds a version, which becomes the latest. Lock the task first.
pub async fn save(
    conn: &mut PgConnection,
    before: &TaskVersion,
    input: &TaskInput,
    by: UserId,
    restored_from: Option<i32>,
) -> Result<TaskVersion, Error> {
    let number = before.number + 1;
    let saved = add_version(conn, before.task_id, number, input, by, restored_from).await?;
    sqlx::query!(
        "update rmm_tasks set version = $2 where id = $1",
        before.task_id.as_uuid(),
        number
    )
    .execute(conn)
    .await?;
    Ok(saved)
}

/// The names of the scheduled tasks that still use a task.
pub async fn scheduled<'e>(ex: impl PgExecutor<'e>, id: TaskId) -> Result<Vec<String>, Error> {
    Ok(sqlx::query_scalar!(
        "select name from rmm_scheduled_tasks
         where task_id = $1 and finished_at is null and archived_at is null order by lower(name)",
        id.as_uuid()
    )
    .fetch_all(ex)
    .await?)
}

/// Deletes a task; its versions and runs stay.
pub async fn archive<'e>(ex: impl PgExecutor<'e>, id: TaskId) -> Result<(), Error> {
    let done = sqlx::query!(
        "update rmm_tasks set archived_at = now() where id = $1 and archived_at is null",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}
