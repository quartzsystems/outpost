// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Scheduled tasks: keeping them, and starting a job when one is due.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use authz::{Action, Actor, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{CompanyId, JobId, OffsetDateTime, ScheduledTaskId, Target, TaskId, TaskVersion};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    jobs::{StartedBy, authorize_target, describe},
    schedule::{Schedule, zone},
    start::{
        Filled, ParameterInput, ParameterView, Start, TaskTarget, audited_target, open_secrets,
        stored_parameters, validate_wait,
    },
    tasks::missing as missing_task,
};

/// The clock may be set, and the database be changed by somebody else.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
const MAX_NAME: usize = 100;

/// The latest job of a scheduled task.
#[derive(Debug, Serialize, ToSchema)]
pub struct LastJobView {
    pub id: Uuid,
    pub short_id: i64,
    pub finished: bool,
    /// Whether any of its runs failed or timed out.
    pub any_failed: bool,
}

impl From<db::scheduled_tasks::LastJob> for LastJobView {
    fn from(j: db::scheduled_tasks::LastJob) -> Self {
        Self {
            id: j.id.as_uuid(),
            short_id: j.short_id,
            finished: j.finished,
            any_failed: j.any_failed,
        }
    }
}

/// A task that runs at set times.
#[derive(Debug, Serialize, ToSchema)]
pub struct ScheduledTaskView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/scheduled-tasks/123456789`.
    pub short_id: i64,
    pub name: String,
    pub task_id: Uuid,
    pub task_short_id: i64,
    pub task_name: String,
    /// The version it always runs; null for the latest.
    #[schema(required = true)]
    pub version: Option<i32>,
    pub parameters: Vec<ParameterView>,
    pub target: TaskTarget,
    /// The name of the site or company it is for.
    #[schema(required = true)]
    pub target_name: Option<String>,
    /// How long runs wait for offline devices; null for not at all.
    #[schema(required = true)]
    pub wait_seconds: Option<u32>,
    pub schedule: Schedule,
    pub time_zone: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub last_at: Option<OffsetDateTime>,
    pub paused: bool,
    /// Why it paused itself; null if a person paused it.
    #[schema(required = true)]
    pub pause_reason: Option<String>,
    /// Set once it will not run any more.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub finished_at: Option<OffsetDateTime>,
    /// It runs with this person's permissions.
    pub saved_by: StartedBy,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    #[schema(required = true)]
    pub last_job: Option<LastJobView>,
}

impl ScheduledTaskView {
    fn new(e: db::scheduled_tasks::ScheduledTask) -> ApiResult<Self> {
        Ok(Self {
            id: e.id.as_uuid(),
            short_id: e.short_id,
            name: e.name,
            task_id: e.task_id.as_uuid(),
            task_short_id: e.task_short_id,
            task_name: e.task_name,
            version: e.version.map(|(_, number)| number),
            parameters: stored_parameters(e.parameters),
            target: e.target.into(),
            target_name: e.site_name.or(e.company_name),
            wait_seconds: e.wait,
            schedule: serde_json::from_value(e.schedule).map_err(ApiError::internal)?,
            time_zone: e.time_zone,
            next_at: e.next_at,
            last_at: e.last_at,
            paused: e.paused,
            pause_reason: e.pause_reason,
            finished_at: e.finished_at,
            saved_by: StartedBy {
                id: e.saved_by.as_uuid(),
                name: e.saved_by_name,
            },
            created_at: e.created_at,
            updated_at: e.updated_at,
            last_job: e.last_job.map(Into::into),
        })
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ScheduledTaskList {
    pub items: Vec<ScheduledTaskView>,
}

/// One time a scheduled task was due.
#[derive(Debug, Serialize, ToSchema)]
pub struct FiringView {
    pub id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub due_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub fired_at: OffsetDateTime,
    /// Null if it was skipped.
    #[schema(required = true)]
    pub job: Option<LastJobView>,
    /// Why it was skipped.
    pub reason: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FiringList {
    pub items: Vec<FiringView>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveScheduledTask {
    /// The task's name if left out.
    #[serde(default)]
    pub name: Option<String>,
    pub task_id: Uuid,
    /// The version it always runs. The latest if left out.
    #[serde(default)]
    pub version: Option<i32>,
    /// A secret that is left out stays as it was.
    #[serde(default)]
    pub parameters: Vec<ParameterInput>,
    pub target: TaskTarget,
    /// How long runs wait for offline devices, 1 minute to 30 days. Null:
    /// only on devices that are online then.
    #[schema(required = true)]
    pub wait_seconds: Option<u32>,
    pub schedule: Schedule,
    /// Such as `America/New_York`.
    pub time_zone: String,
}

fn no_such_entry() -> ApiError {
    ApiError::not_found("No such scheduled task.")
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_entry(),
        other => other.into(),
    }
}

/// Whether the actor sees one that reaches into these companies: with access
/// to all of them. One for all devices is everybody's.
fn sees(current: &CurrentSession, target: &Target, companies: &[CompanyId]) -> bool {
    *target == Target::All
        || current.companies().is_none()
        || !companies.is_empty()
            && companies.iter().all(|c| {
                current
                    .authorize(Action::JobRead, Resource::Company(*c))
                    .is_ok()
            })
}

/// One the actor sees, by id or short id, locked.
async fn visible(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<db::scheduled_tasks::ScheduledTask> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let id = match id.parse::<Uuid>() {
        Ok(uuid) => ScheduledTaskId::from_uuid(uuid),
        Err(_) => {
            let short_id = id.parse().map_err(|_| no_such_entry())?;
            db::scheduled_tasks::id_for_short_id(&mut *conn, short_id)
                .await
                .map_err(missing)?
        }
    };
    let entry = db::scheduled_tasks::get_for_update(conn, id)
        .await
        .map_err(missing)?;
    let companies = db::scheduled_tasks::companies_of(conn, &entry.target).await?;
    if sees(current, &entry.target, &companies) {
        Ok(entry)
    } else {
        Err(no_such_entry())
    }
}

/// Whether somebody may run tasks on all of a target.
async fn may_run(
    conn: &mut db::PgConnection,
    actor: &Actor<'_>,
    target: &Target,
) -> ApiResult<bool> {
    let companies = db::scheduled_tasks::companies_of(conn, target).await?;
    if companies.is_empty() {
        // All devices, or what it was for is gone.
        return Ok(authz::authorize(actor, Action::TaskRunEverywhere, Resource::Instance).is_ok());
    }
    Ok(companies
        .into_iter()
        .all(|c| authz::authorize(actor, Action::TaskRun, Resource::Company(c)).is_ok()))
}

/// One the actor may change.
async fn changeable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<db::scheduled_tasks::ScheduledTask> {
    let entry = visible(conn, current, id).await?;
    if may_run(conn, &current.actor(), &entry.target).await? {
        Ok(entry)
    } else {
        Err(authz::Denied.into())
    }
}

fn audit<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    id: ScheduledTaskId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "scheduled_task",
        resource_id: Some(id.as_uuid()),
        ip,
        detail,
    }
}

/// List scheduled tasks for devices you may see, by name.
#[utoipa::path(
    get,
    path = "/rmm/scheduled-tasks",
    tag = "rmm",
    operation_id = "listScheduledTasks",
    security(("session" = [])),
    responses(
        (status = OK, description = "Every one, finished ones too", body = ScheduledTaskList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<ScheduledTaskList>> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let mut entries = db::scheduled_tasks::list(&mut *conn).await?;
    if current.companies().is_some() {
        let mut companies = db::scheduled_tasks::companies(&mut *conn).await?;
        entries.retain(|e| {
            let companies = companies.remove(&e.id).unwrap_or_default();
            sees(&current, &e.target, &companies)
        });
    }
    let items = entries
        .into_iter()
        .map(ScheduledTaskView::new)
        .collect::<ApiResult<_>>()?;
    Ok(axum::Json(ScheduledTaskList { items }))
}

/// Get a scheduled task by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/scheduled-tasks/{id}",
    tag = "rmm",
    operation_id = "getScheduledTask",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The scheduled task", body = ScheduledTaskView),
        (status = NOT_FOUND, description = "No such scheduled task",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<ScheduledTaskView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let entry = visible(&mut tx, &current, &id).await?;
    Ok(axum::Json(ScheduledTaskView::new(entry)?))
}

/// Checks what was sent and stores it.
async fn save(
    rmm: &Rmm,
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    ip: Option<IpAddr>,
    before: Option<db::scheduled_tasks::ScheduledTask>,
    body: SaveScheduledTask,
) -> ApiResult<ScheduledTaskView> {
    let mut target = body.target.validate()?;
    // Devices that were archived since then are not in the way.
    if let Some(before) = &before
        && let (Target::Devices(new), Target::Devices(old)) = (&mut target, &before.target)
    {
        let here = db::jobs::candidates(&mut *conn, &before.target).await?;
        new.retain(|id| !old.contains(id) || here.iter().any(|d| d.device == *id));
        if new.is_empty() {
            return Err(ApiError::validation("device_ids: these were all archived"));
        }
    }
    authorize_target(&mut *conn, current, &target).await?;
    let wait = validate_wait(body.wait_seconds)?;
    body.schedule.validate()?;
    let (zone, time_zone) = zone(&body.time_zone)?;

    let task = TaskId::from_uuid(body.task_id);
    // Locked, so that it is not deleted meanwhile.
    let latest = db::tasks::latest_for_update(&mut *conn, task)
        .await
        .map_err(missing_task)?;
    let version = match body.version {
        Some(number) => db::tasks::version(&mut *conn, task, number)
            .await
            .map_err(missing_task)?,
        None => latest,
    };
    let name = body.name.as_deref().map_or("", str::trim);
    let name = if name.is_empty() {
        &version.input.name
    } else {
        name
    };
    if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(ApiError::validation(format!(
            "name: must be at most {MAX_NAME} characters"
        )));
    }

    let id = before.as_ref().map_or_else(ScheduledTaskId::new, |b| b.id);
    let kept = match &before {
        Some(b) if b.task_id == task => {
            open_secrets(&rmm.command_keys, id.as_uuid(), b.secrets.as_deref())
                .map_err(ApiError::internal)?
        }
        _ => BTreeMap::new(),
    };
    let filled = Filled::new(version.input.content.parameters(), &body.parameters, &kept)?;

    let schedule = json!(body.schedule);
    let now = OffsetDateTime::now_utc();
    // An interval goes on as it was if nothing about it changed.
    let last = before
        .as_ref()
        .filter(|b| b.schedule == schedule)
        .and_then(|b| b.next_at);
    let next_at = match last {
        Some(due) if due > now && matches!(body.schedule, Schedule::Every { .. }) => due,
        _ => body
            .schedule
            .next(now, None, &zone)
            .ok_or_else(|| ApiError::validation("at: this time has passed"))?,
    };
    let input = db::scheduled_tasks::Input {
        name: name.to_owned(),
        task_id: task,
        version: body.version.map(|_| version.id),
        parameters: json!(filled.shown),
        secrets: filled.seal(&rmm.command_keys, id.as_uuid())?,
        target,
        wait,
        schedule,
        time_zone,
        next_at: Some(next_at),
    };
    let saved = db::scheduled_tasks::save(&mut *conn, id, &input, current.user().id).await?;
    let detail = json!({
        "name": saved.name,
        "task": task,
        "task_name": version.input.name,
        "version": body.version,
        "parameters": filled.shown,
        "target": audited_target(&saved.target),
        "wait_seconds": wait,
        "schedule": saved.schedule,
        "time_zone": saved.time_zone,
    });
    let action = if before.is_some() {
        "scheduled_task.update"
    } else {
        "scheduled_task.create"
    };
    db::audit::record(&mut *conn, &audit(current, ip, action, id, detail)).await?;
    ScheduledTaskView::new(saved)
}

/// Run a task at set times.
#[utoipa::path(
    post,
    path = "/rmm/scheduled-tasks",
    tag = "rmm",
    operation_id = "createScheduledTask",
    request_body = SaveScheduledTask,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The scheduled task", body = ScheduledTaskView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task, version, device, site or company",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SaveScheduledTask>,
) -> ApiResult<Response> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let saved = save(&rmm, &mut tx, &current, ip, None, body).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.schedules_changed.notify_one();
    Ok((StatusCode::CREATED, axum::Json(saved)).into_response())
}

/// Change a scheduled task. It is then neither paused nor finished, and runs
/// with your permissions.
#[utoipa::path(
    put,
    path = "/rmm/scheduled-tasks/{id}",
    tag = "rmm",
    operation_id = "updateScheduledTask",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    request_body = SaveScheduledTask,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The scheduled task", body = ScheduledTaskView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND,
            description = "No such scheduled task, task, version, device, site or company",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<SaveScheduledTask>,
) -> ApiResult<axum::Json<ScheduledTaskView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let before = changeable(&mut tx, &current, &id).await?;
    let saved = save(&rmm, &mut tx, &current, ip, Some(before), body).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.schedules_changed.notify_one();
    Ok(axum::Json(saved))
}

/// Delete a scheduled task. What it started stays, and goes on.
#[utoipa::path(
    delete,
    path = "/rmm/scheduled-tasks/{id}",
    tag = "rmm",
    operation_id = "deleteScheduledTask",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such scheduled task",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let entry = changeable(&mut tx, &current, &id).await?;
    db::scheduled_tasks::archive(&mut *tx, entry.id).await?;
    let detail = json!({ "name": entry.name, "task_name": entry.task_name });
    let audit = audit(&current, ip, "scheduled_task.delete", entry.id, detail);
    db::audit::record(&mut *tx, &audit).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Pause a scheduled task until it is resumed.
#[utoipa::path(
    post,
    path = "/rmm/scheduled-tasks/{id}/pause",
    tag = "rmm",
    operation_id = "pauseScheduledTask",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The scheduled task", body = ScheduledTaskView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such scheduled task",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "It has finished (`finished`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn pause(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<ScheduledTaskView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let mut entry = changeable(&mut tx, &current, &id).await?;
    unfinished(&entry)?;
    if !entry.paused {
        db::scheduled_tasks::pause(&mut *tx, entry.id, None).await?;
        let detail = json!({ "name": entry.name });
        let audit = audit(&current, ip, "scheduled_task.pause", entry.id, detail);
        db::audit::record(&mut *tx, &audit).await?;
        entry = db::scheduled_tasks::get(&mut *tx, entry.id).await?;
        tx.commit().await.map_err(ApiError::internal)?;
    }
    Ok(axum::Json(ScheduledTaskView::new(entry)?))
}

fn unfinished(entry: &db::scheduled_tasks::ScheduledTask) -> ApiResult<()> {
    if entry.finished_at.is_some() {
        return Err(ApiError::conflict("finished", "It has finished."));
    }
    Ok(())
}

/// Let a paused scheduled task go on, with your permissions from now on.
#[utoipa::path(
    post,
    path = "/rmm/scheduled-tasks/{id}/resume",
    tag = "rmm",
    operation_id = "resumeScheduledTask",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The scheduled task", body = ScheduledTaskView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such scheduled task",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT,
            description = "It has finished (`finished`), or its time has passed (`passed`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn resume(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<ScheduledTaskView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let mut entry = changeable(&mut tx, &current, &id).await?;
    unfinished(&entry)?;
    if entry.paused {
        let schedule: Schedule =
            serde_json::from_value(entry.schedule.clone()).map_err(ApiError::internal)?;
        let (zone, _) = zone(&entry.time_zone)?;
        let next = schedule
            .next(OffsetDateTime::now_utc(), None, &zone)
            .ok_or_else(|| {
                ApiError::conflict("passed", "Its time has passed. Choose another one.")
            })?;
        db::scheduled_tasks::resume(&mut *tx, entry.id, next, current.user().id).await?;
        let detail = json!({ "name": entry.name });
        let audit = audit(&current, ip, "scheduled_task.resume", entry.id, detail);
        db::audit::record(&mut *tx, &audit).await?;
        entry = db::scheduled_tasks::get(&mut *tx, entry.id).await?;
        tx.commit().await.map_err(ApiError::internal)?;
        rmm.schedules_changed.notify_one();
    }
    Ok(axum::Json(ScheduledTaskView::new(entry)?))
}

/// List the last 200 times a scheduled task was due, the newest first.
#[utoipa::path(
    get,
    path = "/rmm/scheduled-tasks/{id}/firings",
    tag = "rmm",
    operation_id = "listScheduledTaskFirings",
    params(("id" = String, Path, description = "Scheduled task id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The times", body = FiringList),
        (status = NOT_FOUND, description = "No such scheduled task",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn firings(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<FiringList>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let entry = visible(&mut tx, &current, &id).await?;
    let firings = db::scheduled_tasks::firings(&mut *tx, entry.id).await?;
    Ok(axum::Json(FiringList {
        items: firings
            .into_iter()
            .map(|f| FiringView {
                id: f.id,
                due_at: f.due_at,
                fired_at: f.fired_at,
                job: f.job.map(Into::into),
                reason: f.reason,
            })
            .collect(),
    }))
}

/// What becomes of a scheduled task that is due.
enum Due {
    Started(JobId),
    Skipped(&'static str),
    /// It cannot run until somebody looks at it.
    Paused(String),
}

impl Rmm {
    /// Starts what is due, for as long as the server runs.
    pub(crate) async fn keep_schedules(self) {
        loop {
            let wait = match self.fire_one().await {
                Ok(true) => continue,
                Ok(false) => match db::scheduled_tasks::next_due(&self.pool).await {
                    Ok(Some(next)) => (next - OffsetDateTime::now_utc())
                        .try_into()
                        .unwrap_or(Duration::ZERO)
                        .clamp(Duration::from_millis(20), LOOK_AGAIN),
                    Ok(None) => LOOK_AGAIN,
                    Err(e) => {
                        tracing::error!(error = %e, "cannot look for scheduled tasks");
                        LOOK_AGAIN
                    }
                },
                Err(e) => {
                    tracing::error!(error = ?e, "cannot start a scheduled task");
                    LOOK_AGAIN
                }
            };
            let _ = tokio::time::timeout(wait, self.schedules_changed.notified()).await;
        }
    }

    /// Takes one that is due and starts its job. Whether there was one.
    async fn fire_one(&self) -> ApiResult<bool> {
        let mut tx = self.pool.begin().await.map_err(ApiError::internal)?;
        let Some(entry) = db::scheduled_tasks::claim(&mut tx).await? else {
            return Ok(false);
        };
        let schedule = serde_json::from_value::<Schedule>(entry.schedule.clone());
        let due = match (&schedule, zone(&entry.time_zone)) {
            (Ok(schedule), Ok((zone, _))) => {
                let next = schedule.next(OffsetDateTime::now_utc(), entry.next_at, &zone);
                (self.fire(&mut tx, &entry).await?, next)
            }
            _ => (Due::Paused("its schedule cannot be read".into()), None),
        };
        let started = match due {
            (Due::Started(job), next) => {
                db::scheduled_tasks::fired(&mut tx, &entry, Some(job), "", next).await?;
                Some(job)
            }
            (Due::Skipped(reason), next) => {
                tracing::info!(name = entry.name, reason, "skipped a scheduled task");
                db::scheduled_tasks::fired(&mut tx, &entry, None, reason, next).await?;
                None
            }
            (Due::Paused(reason), _) => {
                tracing::warn!(name = entry.name, reason, "paused a scheduled task");
                db::scheduled_tasks::pause(&mut *tx, entry.id, Some(&reason)).await?;
                let audit = db::audit::Entry {
                    actor_id: None,
                    company_id: None,
                    action: "scheduled_task.pause",
                    resource_type: "scheduled_task",
                    resource_id: Some(entry.id.as_uuid()),
                    ip: None,
                    detail: json!({ "name": entry.name, "reason": reason }),
                };
                db::audit::record(&mut *tx, &audit).await?;
                None
            }
        };
        tx.commit().await.map_err(ApiError::internal)?;
        if let Some(job) = started {
            tracing::info!(name = entry.name, "started a scheduled task");
            self.deliver_job(job);
        }
        Ok(true)
    }

    async fn fire(
        &self,
        conn: &mut db::PgConnection,
        entry: &db::scheduled_tasks::ScheduledTask,
    ) -> ApiResult<Due> {
        let who = &entry.saved_by_name;
        let Some((user, access)) = db::users::access(&mut *conn, entry.saved_by).await? else {
            return Ok(Due::Paused(format!(
                "the account of {who}, who last saved it, was deleted"
            )));
        };
        let actor = Actor {
            user_id: user.id,
            role: user.role,
            access: &access,
        };
        if !may_run(&mut *conn, &actor, &entry.target).await? {
            return Ok(Due::Paused(format!(
                "{who}, who last saved it, may not run tasks on all of its devices any more"
            )));
        }
        if db::scheduled_tasks::is_busy(&mut *conn, entry.id).await? {
            return Ok(Due::Skipped("the time before had not finished"));
        }
        let version = match entry.version {
            Some((id, _)) => db::tasks::version_by_id(&mut *conn, id).await,
            None => db::tasks::latest(&mut *conn, entry.task_id).await,
        };
        let version = match version {
            Ok(version) => version,
            Err(db::Error::NotFound) => return Ok(Due::Paused("its task was deleted".into())),
            Err(e) => return Err(e.into()),
        };
        let filled = match self.refill(entry, &version) {
            Ok(filled) => filled,
            Err(why) => return Ok(Due::Paused(why)),
        };
        let start = Start {
            version: &version,
            filled: &filled,
            target: &entry.target,
            wait: entry.wait,
            by: Some(entry.saved_by),
            scheduled: Some(entry.id),
        };
        let Some((job, short_id)) = self.start(&mut *conn, &start).await? else {
            return Ok(Due::Skipped("there were no devices to run it on"));
        };
        let mut detail = describe(&version, &filled, &entry.target, short_id);
        if let Some(detail) = detail.as_object_mut() {
            detail.insert("scheduled_task".into(), json!(entry.id));
            detail.insert("scheduled_task_name".into(), json!(entry.name));
        }
        let audit = db::audit::Entry {
            actor_id: Some(entry.saved_by),
            company_id: None,
            action: "job.create",
            resource_type: "job",
            resource_id: Some(job.as_uuid()),
            ip: None,
            detail,
        };
        db::audit::record(conn, &audit).await?;
        Ok(Due::Started(job))
    }

    /// Its parameters, for a version that may be newer than they are.
    fn refill(
        &self,
        entry: &db::scheduled_tasks::ScheduledTask,
        version: &TaskVersion,
    ) -> Result<Filled, String> {
        let kept = open_secrets(
            &self.command_keys,
            entry.id.as_uuid(),
            entry.secrets.as_deref(),
        )?;
        let wanted = version.input.content.parameters();
        let given: Vec<ParameterInput> = stored_parameters(entry.parameters.clone())
            .into_iter()
            .filter(|p| wanted.iter().any(|w| w.name.eq_ignore_ascii_case(&p.name)))
            .filter_map(|p| {
                Some(ParameterInput {
                    name: p.name,
                    value: p.value?,
                })
            })
            .collect();
        Filled::new(wanted, &given, &kept).map_err(|e| {
            format!(
                "its parameters do not fit the task any more: {}",
                e.detail()
            )
        })
    }
}
