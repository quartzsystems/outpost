// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Jobs and their runs: starting, stopping and looking at them.

use std::{collections::BTreeMap, net::IpAddr};

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use db::scheduled_tasks::Reach;
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path, Query},
};
use model::{
    CompanyId, DeviceId, JobId, OffsetDateTime, RunCounts, RunId, RunStatus, ScheduledTaskId,
    SiteId, Target, TaskId, TaskSettings, TaskVersion, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{authorize_in, no_such_device, readable, view_enum},
    runs::MAX_WATCHED,
    start::{
        DEFAULT_WAIT, Filled, ParameterInput, ParameterView, Start, TargetSummary, TaskTarget,
        audited_target, stored_parameters, validate_wait,
    },
    tasks::{TaskKindView, missing as missing_task},
};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

view_enum!(
    /// `sent`: the device has it and starts it next. `expired`: the device
    /// did not connect in time. `skipped`: not for this device.
    RunStatusView from RunStatus {
        Queued, Sent, Running, Succeeded, Failed, TimedOut, Cancelled, Expired, Skipped
    }
);

/// How many runs have which status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct RunCountsView {
    pub queued: i64,
    pub sent: i64,
    pub running: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub timed_out: i64,
    pub cancelled: i64,
    pub expired: i64,
    pub skipped: i64,
}

impl RunCountsView {
    pub fn add(&mut self, status: RunStatus, n: i64) {
        *match status {
            RunStatus::Queued => &mut self.queued,
            RunStatus::Sent => &mut self.sent,
            RunStatus::Running => &mut self.running,
            RunStatus::Succeeded => &mut self.succeeded,
            RunStatus::Failed => &mut self.failed,
            RunStatus::TimedOut => &mut self.timed_out,
            RunStatus::Cancelled => &mut self.cancelled,
            RunStatus::Expired => &mut self.expired,
            RunStatus::Skipped => &mut self.skipped,
        } += n;
    }
}

impl From<RunCounts> for RunCountsView {
    fn from(c: RunCounts) -> Self {
        Self {
            queued: c.queued,
            sent: c.sent,
            running: c.running,
            succeeded: c.succeeded,
            failed: c.failed,
            timed_out: c.timed_out,
            cancelled: c.cancelled,
            expired: c.expired,
            skipped: c.skipped,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StartedBy {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FromSchedule {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    Devices,
    Site,
    Company,
    Group,
    All,
}

/// One request to run a task.
#[derive(Debug, Serialize, ToSchema)]
pub struct JobView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/task-history/123456789`.
    pub short_id: i64,
    pub task_id: Uuid,
    pub task_short_id: i64,
    /// As it was called then.
    pub task_name: String,
    pub task_deleted: bool,
    pub kind: TaskKindView,
    pub version: i32,
    /// The person who started it, or who last saved the scheduled task that
    /// did.
    #[schema(required = true)]
    pub started_by: Option<StartedBy>,
    /// The scheduled task that started it; null for a person.
    #[schema(required = true)]
    pub schedule: Option<FromSchedule>,
    pub parameters: Vec<ParameterView>,
    pub target: TargetKind,
    /// The name of the site, company or group it was for.
    #[schema(required = true)]
    pub target_name: Option<String>,
    /// Of its runs on devices you may see.
    pub counts: RunCountsView,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Runs wait for their devices until then.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub finished_at: Option<OffsetDateTime>,
}

impl From<db::jobs::Job> for JobView {
    fn from(j: db::jobs::Job) -> Self {
        Self {
            id: j.id.as_uuid(),
            short_id: j.short_id,
            task_id: j.task_id.as_uuid(),
            task_short_id: j.task_short_id,
            task_name: j.task_name,
            task_deleted: j.task_deleted,
            kind: j.kind.into(),
            version: j.version,
            started_by: j.started_by.map(|(id, name)| StartedBy {
                id: id.as_uuid(),
                name,
            }),
            schedule: j.scheduled.map(|(id, short_id, name)| FromSchedule {
                id: id.as_uuid(),
                short_id,
                name,
            }),
            parameters: stored_parameters(j.parameters),
            target: match j.target.as_str() {
                "site" => TargetKind::Site,
                "company" => TargetKind::Company,
                "group" => TargetKind::Group,
                "all" => TargetKind::All,
                _ => TargetKind::Devices,
            },
            target_name: j.site_name.or(j.company_name).or(j.group_name),
            counts: j.counts.into(),
            created_at: j.created_at,
            expires_at: j.expires_at,
            finished_at: j.finished_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct JobPage {
    pub items: Vec<JobView>,
    pub matching: i64,
}

/// What became of a row of a Script Editor task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RowResult {
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RowResultView {
    pub row_id: String,
    pub result: RowResult,
    /// How often its script was started in its last round.
    pub tries: u32,
    /// How often it was its turn: more than once in a loop.
    pub rounds: u32,
    #[schema(required = true)]
    pub exit_code: Option<i32>,
}

/// A job on one device.
#[derive(Debug, Serialize, ToSchema)]
pub struct RunView {
    pub id: Uuid,
    pub job_id: Uuid,
    pub job_short_id: i64,
    pub task_id: Uuid,
    pub task_short_id: i64,
    pub task_name: String,
    pub kind: TaskKindView,
    /// The person or the scheduled task that started it.
    pub started_by: String,
    pub scheduled: bool,
    pub device_id: Uuid,
    pub device_short_id: i64,
    pub device_name: String,
    pub company_id: Uuid,
    pub company_name: String,
    pub site_name: String,
    pub status: RunStatusView,
    /// Why it ended as it did, if there is more to say.
    pub reason: String,
    #[schema(required = true)]
    pub exit_code: Option<i32>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub sent_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub started_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub finished_at: Option<OffsetDateTime>,
    /// Somebody wants it stopped; it ends once its device says so.
    pub cancel_requested: bool,
    /// How much it printed, in bytes; not all of it may be kept.
    pub output_bytes: i64,
    /// Its output was kept as long as the settings say, and is gone.
    pub output_removed: bool,
    /// For a Script Editor task, in the order they ran.
    pub rows: Vec<RowResultView>,
}

impl From<db::jobs::Run> for RunView {
    fn from(r: db::jobs::Run) -> Self {
        Self {
            id: r.id.as_uuid(),
            job_id: r.job_id.as_uuid(),
            job_short_id: r.job_short_id,
            task_id: r.task_id.as_uuid(),
            task_short_id: r.task_short_id,
            task_name: r.task_name,
            kind: r.kind.into(),
            scheduled: r.scheduled_name.is_some(),
            started_by: r.scheduled_name.or(r.started_by).unwrap_or_default(),
            device_id: r.device_id.as_uuid(),
            device_short_id: r.device_short_id,
            device_name: r.device_name,
            company_id: r.company_id.as_uuid(),
            company_name: r.company_name,
            site_name: r.site_name,
            status: r.status.into(),
            reason: r.reason,
            exit_code: r.exit_code,
            created_at: r.created_at,
            sent_at: r.sent_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
            cancel_requested: r.cancel_requested,
            output_bytes: r.output_bytes,
            output_removed: r.output_removed,
            rows: serde_json::from_value(r.rows).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RunList {
    pub items: Vec<RunView>,
}

/// A piece of what a run printed.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OutputPiece {
    /// Where in all that was printed it starts, in bytes. A gap before it was
    /// left out.
    pub position: i64,
    /// The row of a Script Editor task it came from; empty for none.
    pub row_id: String,
    pub text: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RunOutput {
    pub pieces: Vec<OutputPiece>,
    /// How much was printed in all, in bytes.
    pub bytes: i64,
    pub removed: bool,
}

const fn default_wait() -> Option<u32> {
    Some(DEFAULT_WAIT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewJob {
    pub task_id: Uuid,
    pub target: TaskTarget,
    #[serde(default)]
    pub parameters: Vec<ParameterInput>,
    /// How long runs wait for offline devices, 1 minute to 30 days; a day if
    /// left out. Null: only on devices that are online now.
    #[serde(default = "default_wait")]
    pub wait_seconds: Option<u32>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewJob {
    pub task_id: Uuid,
    pub target: TaskTarget,
}

/// Runs the same again on the devices where it failed.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RunAgain {
    /// The secret ones are needed again: a job's are deleted when it ends.
    /// The others stay as they were unless given.
    #[serde(default)]
    pub parameters: Vec<ParameterInput>,
    #[serde(default = "default_wait")]
    pub wait_seconds: Option<u32>,
}

pub(crate) fn who(current: &CurrentSession) -> String {
    let user = current.user();
    format!("{} {}", user.first_name, user.last_name)
        .trim()
        .to_owned()
}

pub fn no_such_job() -> ApiError {
    ApiError::not_found("No such job.")
}

fn no_such_run() -> ApiError {
    ApiError::not_found("No such run.")
}

/// Whether the actor may run tasks there. What they cannot see does not
/// exist.
pub(crate) async fn authorize_target(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    target: &Target,
) -> ApiResult<()> {
    let missing = || match target {
        Target::Site(_) => ApiError::not_found("No such site."),
        Target::Company(_) => ApiError::not_found("No such company."),
        Target::Group(_) => ApiError::not_found("No such group."),
        _ => ApiError::not_found("One of the devices does not exist, or was archived."),
    };
    if let Target::Devices(ids) = target
        && db::jobs::candidates(&mut *conn, target).await?.len() != ids.len()
    {
        return Err(missing());
    }
    let companies = match db::scheduled_tasks::reach(conn, target).await? {
        Reach::Everywhere => {
            return current.authorize(Action::TaskRunEverywhere, Resource::Instance);
        }
        Reach::Companies(companies) => companies,
    };
    if companies.is_empty() {
        return Err(missing());
    }
    for company in companies {
        authorize_in(current, Action::TaskRun, company, missing)?;
    }
    Ok(())
}

async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<JobId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(JobId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_job())?;
    db::jobs::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_job(),
        other => other.into(),
    }
}

/// A job with runs the actor may see, by id or short id.
async fn visible(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<db::jobs::Job> {
    current.authorize(Action::JobList, Resource::Instance)?;
    let id = resolve(conn, id).await?;
    db::jobs::get(conn, id, current.companies().as_deref())
        .await
        .map_err(missing)
}

/// A run the actor may do this to.
async fn run_for(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    action: Action,
    id: Uuid,
) -> ApiResult<db::jobs::Run> {
    let run = db::jobs::run(conn, RunId::from_uuid(id))
        .await
        .map_err(|e| match e {
            db::Error::NotFound => no_such_run(),
            other => other.into(),
        })?;
    authorize_in(current, action, run.company_id, no_such_run)?;
    Ok(run)
}

/// What the audit log says of a job. Its runs have the devices.
fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    job: JobId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "job",
        resource_id: Some(job.as_uuid()),
        ip,
        detail,
    }
}

/// How a job is described where it starts.
pub(crate) fn describe(
    version: &TaskVersion,
    filled: &Filled,
    target: &Target,
    short_id: i64,
) -> serde_json::Value {
    json!({
        "job": short_id,
        "task": version.task_id,
        "task_name": version.input.name,
        "version": version.number,
        "version_id": version.id,
        "target": audited_target(target),
        "parameters": filled.shown,
    })
}

/// Run a task now. The answer comes before any device is asked.
#[utoipa::path(
    post,
    path = "/rmm/jobs",
    tag = "rmm",
    operation_id = "createJob",
    request_body = NewJob,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The job", body = JobView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task, device, site or company",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input, or the target has no devices (`no_devices`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<NewJob>,
) -> ApiResult<Response> {
    let target = body.target.validate()?;
    let wait = validate_wait(body.wait_seconds)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    authorize_target(&mut tx, &current, &target).await?;
    let version = db::tasks::latest(&mut *tx, TaskId::from_uuid(body.task_id))
        .await
        .map_err(missing_task)?;
    let filled = Filled::new(
        version.input.content.parameters(),
        &body.parameters,
        &BTreeMap::new(),
    )?;
    let job = commit(
        &rmm, tx, &current, ip, &version, &filled, &target, wait, None,
    )
    .await?;
    Ok((StatusCode::CREATED, axum::Json(job)).into_response())
}

/// Stores a job somebody started, and has it sent.
#[allow(clippy::too_many_arguments)]
async fn commit(
    rmm: &Rmm,
    mut tx: db::Transaction<'_, db::Postgres>,
    current: &CurrentSession,
    ip: Option<IpAddr>,
    version: &TaskVersion,
    filled: &Filled,
    target: &Target,
    wait: Option<u32>,
    again: Option<JobId>,
) -> ApiResult<JobView> {
    let start = Start {
        version,
        filled,
        target,
        wait,
        by: Some(current.user().id),
        scheduled: None,
    };
    let Some((id, short_id)) = rmm.start(&mut tx, &start).await? else {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "no_devices",
            "There are no devices to run it on.",
        ));
    };
    let mut detail = describe(version, filled, target, short_id);
    if let (Some(detail), Some(again)) = (detail.as_object_mut(), again) {
        detail.insert("again".into(), json!(again));
    }
    db::audit::record(&mut *tx, &entry(current, ip, "job.create", id, detail)).await?;
    let job = db::jobs::get(&mut *tx, id, current.companies().as_deref()).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.deliver_job(id);
    Ok(job.into())
}

/// How many devices a task would run on, and how many it would skip.
#[utoipa::path(
    post,
    path = "/rmm/jobs/preview",
    tag = "rmm",
    operation_id = "previewJob",
    request_body = PreviewJob,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "What would happen now", body = TargetSummary),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task, device, site or company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn preview(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Json(body): Json<PreviewJob>,
) -> ApiResult<axum::Json<TargetSummary>> {
    let target = body.target.validate()?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    authorize_target(&mut conn, &current, &target).await?;
    let version = db::tasks::latest(&mut *conn, TaskId::from_uuid(body.task_id))
        .await
        .map_err(missing_task)?;
    Ok(axum::Json(
        rmm.summarize(&mut conn, &version, &target).await?,
    ))
}

/// How the runs of a job went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobResult {
    /// At least one failed or timed out.
    AnyFailed,
    AllSucceeded,
    /// Still running, or waiting.
    Unfinished,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobListParams {
    /// Words that must each appear in the task's name, who or what started
    /// it, or the name of a device.
    pub q: Option<String>,
    /// Started at or after this time.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub from: Option<OffsetDateTime>,
    /// Started before this time.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub to: Option<OffsetDateTime>,
    pub task_id: Option<Uuid>,
    /// The person who started it by hand.
    pub user_id: Option<Uuid>,
    pub scheduled_task_id: Option<Uuid>,
    /// True: started by a schedule; false: by hand.
    pub scheduled: Option<bool>,
    pub company_id: Option<Uuid>,
    pub site_id: Option<Uuid>,
    #[param(inline)]
    pub result: Option<JobResult>,
    #[param(inline)]
    pub kind: Option<TaskKindView>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

fn limited(limit: Option<u32>) -> ApiResult<i64> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    Ok(limit.into())
}

/// List jobs with runs on devices you may see, the newest first.
#[utoipa::path(
    get,
    path = "/rmm/jobs",
    tag = "rmm",
    operation_id = "listJobs",
    params(JobListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of jobs", body = JobPage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<JobListParams>,
) -> ApiResult<axum::Json<JobPage>> {
    use db::jobs::Went;

    current.authorize(Action::JobList, Resource::Instance)?;
    let only = current.companies();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let page = db::jobs::list(
        &mut conn,
        &db::jobs::ListQuery {
            only: only.as_deref(),
            search: params.q.as_deref().unwrap_or_default(),
            from: params.from,
            to: params.to,
            task: params.task_id.map(TaskId::from_uuid),
            user: params.user_id.map(UserId::from_uuid),
            scheduled_task: params.scheduled_task_id.map(ScheduledTaskId::from_uuid),
            scheduled: params.scheduled,
            company: params.company_id.map(CompanyId::from_uuid),
            site: params.site_id.map(SiteId::from_uuid),
            went: params.result.map(|r| match r {
                JobResult::AnyFailed => Went::AnyFailed,
                JobResult::AllSucceeded => Went::AllSucceeded,
                JobResult::Unfinished => Went::Unfinished,
            }),
            kind: params.kind.map(Into::into),
            offset: params.offset.unwrap_or(0).into(),
            limit: limited(params.limit)?,
        },
    )
    .await?;
    Ok(axum::Json(JobPage {
        items: page.jobs.into_iter().map(Into::into).collect(),
        matching: page.matching,
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct JobStarters {
    pub items: Vec<StartedBy>,
}

/// The people who started the jobs you may see: what the list can be
/// filtered by.
#[utoipa::path(
    get,
    path = "/rmm/jobs/starters",
    tag = "rmm",
    operation_id = "listJobStarters",
    security(("session" = [])),
    responses(
        (status = OK, description = "The people, by name", body = JobStarters),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn starters(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<JobStarters>> {
    current.authorize(Action::JobList, Resource::Instance)?;
    let only = current.companies();
    let people = db::jobs::starters(&rmm.pool, only.as_deref()).await?;
    Ok(axum::Json(JobStarters {
        items: people
            .into_iter()
            .map(|(id, name)| StartedBy {
                id: id.as_uuid(),
                name,
            })
            .collect(),
    }))
}

/// Get a job by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/jobs/{id}",
    tag = "rmm",
    operation_id = "getJob",
    params(("id" = String, Path, description = "Job id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The job", body = JobView),
        (status = NOT_FOUND, description = "No such job",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<JobView>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    Ok(axum::Json(visible(&mut conn, &current, &id).await?.into()))
}

/// List a job's runs on devices you may see, by the device's name.
#[utoipa::path(
    get,
    path = "/rmm/jobs/{id}/runs",
    tag = "rmm",
    operation_id = "listJobRuns",
    params(("id" = String, Path, description = "Job id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The runs", body = RunList),
        (status = NOT_FOUND, description = "No such job",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn runs(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<RunList>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let job = visible(&mut conn, &current, &id).await?;
    let runs = db::jobs::runs(&mut *conn, job.id, current.companies().as_deref()).await?;
    Ok(axum::Json(RunList {
        items: runs.into_iter().map(Into::into).collect(),
    }))
}

/// Stop what has not finished of a job, in every company you may run tasks
/// in. What a device already has ends once the device says so.
#[utoipa::path(
    post,
    path = "/rmm/jobs/{id}/cancel",
    tag = "rmm",
    operation_id = "cancelJob",
    params(("id" = String, Path, description = "Job id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The job", body = JobView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such job",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn cancel(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<JobView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let job = visible(&mut tx, &current, &id).await?;
    let only = current.companies();
    for company in db::jobs::companies(&mut *tx, job.id, only.as_deref()).await? {
        authorize_in(&current, Action::TaskRun, company, no_such_job)?;
    }
    let reason = format!("cancelled by {}", who(&current));
    let what = db::jobs::Stop::Job(job.id);
    let changed = db::jobs::cancel(&mut tx, what, only.as_deref(), &reason).await?;
    if !changed.is_empty() {
        let detail = json!({
            "job": job.short_id,
            "task_name": job.task_name,
            "runs": changed.len(),
        });
        db::audit::record(&mut *tx, &entry(&current, ip, "job.cancel", job.id, detail)).await?;
    }
    let job = db::jobs::get(&mut *tx, job.id, only.as_deref()).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.runs_changed(&changed);
    Ok(axum::Json(job.into()))
}

/// Run a job's version of its task again, on the devices where it failed or
/// timed out.
#[utoipa::path(
    post,
    path = "/rmm/jobs/{id}/run-again",
    tag = "rmm",
    operation_id = "runJobAgain",
    params(("id" = String, Path, description = "Job id or short id")),
    request_body = RunAgain,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new job", body = JobView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such job",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The task was deleted (`task_deleted`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input, or it failed nowhere (`no_devices`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn again(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<RunAgain>,
) -> ApiResult<Response> {
    let wait = validate_wait(body.wait_seconds)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let job = visible(&mut tx, &current, &id).await?;
    if job.task_deleted {
        return Err(ApiError::conflict("task_deleted", "The task was deleted."));
    }
    let failed = db::jobs::failed_devices(&mut *tx, job.id, current.companies().as_deref()).await?;
    let target = Target::Devices(failed.iter().map(|(device, _)| *device).collect());
    for (_, company) in &failed {
        authorize_in(&current, Action::TaskRun, *company, no_such_job)?;
    }
    let version = db::tasks::version_by_id(&mut *tx, job.version_id).await?;
    let mut given = body.parameters;
    for p in stored_parameters(job.parameters) {
        if let Some(value) = p.value
            && !given.iter().any(|g| g.name.eq_ignore_ascii_case(&p.name))
        {
            given.push(ParameterInput {
                name: p.name,
                value,
            });
        }
    }
    let wanted = version.input.content.parameters();
    let filled = Filled::new(wanted, &given, &BTreeMap::new())?;
    let new = commit(
        &rmm,
        tx,
        &current,
        ip,
        &version,
        &filled,
        &target,
        wait,
        Some(job.id),
    )
    .await?;
    Ok((StatusCode::CREATED, axum::Json(new)).into_response())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeviceRunsParams {
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

/// List a device's runs, the newest first.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/runs",
    tag = "rmm",
    operation_id = "listDeviceRuns",
    params(("id" = String, Path, description = "Device id or short id"), DeviceRunsParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "The runs", body = RunList),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn of_device(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
    Query(params): Query<DeviceRunsParams>,
) -> ApiResult<axum::Json<RunList>> {
    let limit = limited(params.limit)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    authorize_in(&current, Action::JobRead, device.company_id, no_such_device)?;
    // It may have run some while it was in another company.
    let only = current.companies();
    let offset = params.offset.unwrap_or(0).into();
    let runs =
        db::jobs::runs_of_device(&mut *conn, device.id, only.as_deref(), offset, limit).await?;
    Ok(axum::Json(RunList {
        items: runs.into_iter().map(Into::into).collect(),
    }))
}

/// Get a run, with the results of a Script Editor task's rows.
#[utoipa::path(
    get,
    path = "/rmm/runs/{id}",
    tag = "rmm",
    operation_id = "getRun",
    params(("id" = Uuid, Path, description = "Run id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The run", body = RunView),
        (status = NOT_FOUND, description = "No such run",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn run(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<RunView>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let run = run_for(&mut conn, &current, Action::JobRead, id).await?;
    Ok(axum::Json(run.into()))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OutputParams {
    /// Only what starts at this position or later (default 0).
    pub from: Option<u32>,
}

/// Get what a run printed: the first and the last 512 KB of it.
#[utoipa::path(
    get,
    path = "/rmm/runs/{id}/output",
    tag = "rmm",
    operation_id = "getRunOutput",
    params(("id" = Uuid, Path, description = "Run id"), OutputParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "The output, in order", body = RunOutput),
        (status = NOT_FOUND, description = "No such run",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn output(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Query(params): Query<OutputParams>,
) -> ApiResult<axum::Json<RunOutput>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let run = run_for(&mut conn, &current, Action::JobRead, id).await?;
    let from = params.from.unwrap_or(0).into();
    let pieces = db::jobs::output(&mut *conn, run.id, from).await?;
    Ok(axum::Json(RunOutput {
        pieces: pieces
            .into_iter()
            .map(|p| OutputPiece {
                position: p.position,
                row_id: p.row_id,
                text: p.text,
            })
            .collect(),
        bytes: run.output_bytes,
        removed: run.output_removed,
    }))
}

/// Stop one run.
#[utoipa::path(
    post,
    path = "/rmm/runs/{id}/cancel",
    tag = "rmm",
    operation_id = "cancelRun",
    params(("id" = Uuid, Path, description = "Run id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The run", body = RunView),
        (status = FORBIDDEN, description = "Needs scripts.run",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such run",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn cancel_run(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<RunView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let run = run_for(&mut tx, &current, Action::TaskRun, id).await?;
    let reason = format!("cancelled by {}", who(&current));
    let what = db::jobs::Stop::Run(run.id);
    let changed = db::jobs::cancel(&mut tx, what, None, &reason).await?;
    if !changed.is_empty() {
        let detail = json!({
            "job": run.job_short_id,
            "task_name": run.task_name,
            "run": run.id,
            "device": run.device_id,
            "device_name": run.device_name,
        });
        let mut entry = entry(&current, ip, "job.cancel", run.job_id, detail);
        entry.company_id = Some(run.company_id);
        db::audit::record(&mut *tx, &entry).await?;
    }
    let run = db::jobs::run(&mut *tx, run.id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.runs_changed(&changed);
    Ok(axum::Json(run.into()))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchRuns {
    /// Up to 20. Instead of those watched before.
    pub run_ids: Vec<Uuid>,
}

/// Watch runs: for 30 seconds from now, what they print arrives on this
/// session's event stream as they do. A page that stays open repeats this
/// before that.
#[utoipa::path(
    post,
    path = "/rmm/runs/watch",
    tag = "rmm",
    operation_id = "watchRuns",
    request_body = WatchRuns,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Watching"),
        (status = NOT_FOUND, description = "No such run",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn watch(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Json(body): Json<WatchRuns>,
) -> ApiResult<StatusCode> {
    if body.run_ids.len() > MAX_WATCHED {
        return Err(ApiError::validation(format!(
            "run_ids: must be at most {MAX_WATCHED}"
        )));
    }
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let mut wanted: Vec<(RunId, DeviceId)> = Vec::new();
    for id in body.run_ids {
        let run = run_for(&mut conn, &current, Action::JobRead, id).await?;
        wanted.push((run.id, run.device_id));
    }
    for device in rmm.watching.watch(current.0.id, &wanted) {
        rmm.tell_watched(device);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskSettingsView {
    /// What runs printed is kept for so many days, 1 to 3650. The runs
    /// themselves stay.
    pub output_days: u16,
}

/// How long what runs printed is kept.
#[utoipa::path(
    get,
    path = "/rmm/task-settings",
    tag = "rmm",
    operation_id = "getTaskSettings",
    security(("session" = [])),
    responses(
        (status = OK, description = "The task settings", body = TaskSettingsView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn settings(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<TaskSettingsView>> {
    current.authorize(Action::SettingsRead, Resource::Instance)?;
    let output_days = db::settings::tasks(&rmm.pool).await?.output_days;
    Ok(axum::Json(TaskSettingsView { output_days }))
}

/// Change how long what runs printed is kept. Older output is deleted soon
/// after.
#[utoipa::path(
    put,
    path = "/rmm/task-settings",
    tag = "rmm",
    operation_id = "updateTaskSettings",
    request_body = TaskSettingsView,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The settings as saved", body = TaskSettingsView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update_settings(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<TaskSettingsView>,
) -> ApiResult<axum::Json<TaskSettingsView>> {
    current.authorize(Action::SettingsUpdate, Resource::Instance)?;
    let after = TaskSettings {
        output_days: body.output_days,
    }
    .normalize()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let before = db::settings::tasks_for_update(&mut *tx).await?;
    if before != after {
        db::settings::set_tasks(&mut *tx, &after).await?;
        db::audit::record(
            &mut *tx,
            &db::audit::Entry {
                actor_id: Some(current.user().id),
                company_id: None,
                action: "settings.update",
                resource_type: "settings",
                resource_id: None,
                ip,
                detail: json!({ "key": "tasks", "from": before, "to": after }),
            },
        )
        .await?;
        tx.commit().await.map_err(ApiError::internal)?;
        rmm.output_days_changed.notify_one();
    }
    Ok(axum::Json(body))
}
