// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What people have devices do about their updates by hand: assess, install,
//! restart. Jobs as those of tasks are, with their own permissions, and the
//! history of all that was installed.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
};

use authz::{Action, Resource};
use axum::{extract::State, http::StatusCode};
use db::{
    jobs::{Candidate, NewRun, Stop, What},
    updates::HistoryFilter,
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path, Query},
};
use model::{
    AgentKind, CompanyId, DeviceId, JobId, OffsetDateTime, OsFamily, RunId, RunStatus, SiteId,
    Target, UpdateId,
};
use patching::Classification;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{DeviceCompany, authorize_in},
    jobs::{RunStatusView, who},
    start::{AT_ONCE, DEFAULT_WAIT, MAX_DEVICES, validate_wait},
    updates::{
        UpdateInstalledBy, check_place, page, read_classification, read_installed_by, several,
        severities,
    },
};

/// The longest a restart is put off, in seconds.
const MAX_DELAY: u32 = 3600;
/// How many rows of a list may be installed at once.
const MAX_CHOSEN: usize = 1000;
/// How many skipped devices are named.
const MAX_NAMED: usize = 50;
/// How many of its latest orders a device's page shows.
const LATEST: i64 = 10;

/// What devices are to do. `restart` needs `devices.manage`, the others
/// `patching.manage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PatchAction {
    /// Look for the updates they need.
    Assess,
    /// Install all that are pending or missing, outside any span.
    InstallAll,
    Restart,
}

impl PatchAction {
    const fn needs(self) -> Action {
        match self {
            Self::Assess | Self::InstallAll => Action::PatchingRun,
            Self::Restart => Action::DeviceRestart,
        }
    }

    const fn audited(self) -> &'static str {
        match self {
            Self::Assess => "patching.assess",
            Self::InstallAll => "patching.install_all",
            Self::Restart => "device.restart",
        }
    }
}

const fn default_wait() -> Option<u32> {
    Some(DEFAULT_WAIT)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPatchJob {
    pub action: PatchAction,
    /// 1 to 10,000.
    pub device_ids: Vec<Uuid>,
    /// Seconds until the restart, up to an hour; for `restart` only.
    #[serde(default)]
    pub delay_seconds: u32,
    /// How long offline devices are waited for, 1 minute to 30 days; a day if
    /// left out. Null: only devices that are online now.
    #[serde(default = "default_wait")]
    pub wait_seconds: Option<u32>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewPatchJob {
    pub action: PatchAction,
    pub device_ids: Vec<Uuid>,
}

/// An update on a device.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChosenUpdate {
    pub device_id: Uuid,
    pub update_id: Uuid,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallUpdates {
    /// 1 to 1,000.
    pub updates: Vec<ChosenUpdate>,
    /// As for other jobs.
    #[serde(default = "default_wait")]
    pub wait_seconds: Option<u32>,
}

#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct SkippedDevice {
    pub device_id: Uuid,
    /// Its friendly name.
    pub name: String,
    pub reason: String,
}

/// On how many devices it is done.
#[derive(Debug, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct PatchJobSummary {
    pub runs: usize,
    /// Of those, the ones that are offline now.
    pub offline: usize,
    pub skipped: usize,
    /// The first 50 of them.
    pub skipped_devices: Vec<SkippedDevice>,
}

/// Why a device cannot do any of this.
fn skipped(d: &Candidate) -> Option<&'static str> {
    (d.family != OsFamily::Windows).then_some("it does not run Windows")
}

impl PatchJobSummary {
    fn add(&mut self, rmm: &Rmm, devices: &[Candidate]) {
        for d in devices {
            if let Some(reason) = skipped(d) {
                self.skipped += 1;
                if self.skipped_devices.len() < MAX_NAMED {
                    self.skipped_devices.push(SkippedDevice {
                        device_id: d.device.as_uuid(),
                        name: d.name.clone(),
                        reason: reason.to_owned(),
                    });
                }
            } else {
                self.runs += 1;
                self.offline += usize::from(!rmm.agents.is_online(d.device, AgentKind::Rmm));
            }
        }
    }
}

fn missing_devices() -> ApiError {
    ApiError::not_found("One of the devices does not exist, or was archived.")
}

/// The devices, if the actor may do this to every one of them.
pub(crate) async fn devices_for(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    action: Action,
    mut ids: Vec<Uuid>,
) -> ApiResult<Vec<Candidate>> {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > MAX_DEVICES {
        return Err(ApiError::validation(format!(
            "device_ids: must be 1 to {MAX_DEVICES}"
        )));
    }
    let count = ids.len();
    let target = Target::Devices(ids.into_iter().map(DeviceId::from_uuid).collect());
    let devices = db::jobs::candidates(conn, &target).await?;
    if devices.len() != count {
        return Err(missing_devices());
    }
    let companies: HashSet<CompanyId> = devices.iter().map(|d| d.company).collect();
    for company in companies {
        authorize_in(current, action, company, missing_devices)?;
    }
    Ok(devices)
}

/// Who orders what, for the audit log.
struct By<'a> {
    current: &'a CurrentSession,
    ip: Option<IpAddr>,
    audited: &'static str,
}

/// Stores a job for these devices and what the audit log says of it. Sending
/// it is for after the commit.
async fn store(
    rmm: &Rmm,
    conn: &mut db::PgConnection,
    by: &By<'_>,
    what: What,
    devices: &[Candidate],
    wait: Option<u32>,
) -> ApiResult<JobId> {
    let runs: Vec<NewRun> = devices
        .iter()
        .map(|d| {
            let (status, reason) = if let Some(reason) = skipped(d) {
                (RunStatus::Skipped, reason)
            } else if wait.is_none() && !rmm.agents.is_online(d.device, AgentKind::Rmm) {
                (RunStatus::Expired, "the device was offline")
            } else {
                (RunStatus::Queued, "")
            };
            NewRun {
                device: d.device,
                company: d.company,
                site: d.site,
                status,
                reason: reason.to_owned(),
            }
        })
        .collect();
    let mut detail = json!({
        "devices": devices.iter().map(|d| d.device).collect::<Vec<_>>(),
        "skipped": devices.iter().filter(|d| skipped(d).is_some()).count(),
    });
    match &what {
        What::Install(updates) => detail["updates"] = json!(updates.len()),
        What::Restart { delay_seconds } => detail["delay_seconds"] = json!(delay_seconds),
        _ => {}
    }
    if let [device] = devices {
        detail["device_name"] = json!(device.name);
    }
    let id = JobId::new();
    let actor = by.current.user().id;
    let target = Target::Devices(devices.iter().map(|d| d.device).collect());
    let wait = wait.map_or(AT_ONCE, |w| time::Duration::seconds(w.into()));
    let new = db::jobs::NewJob {
        id,
        what,
        started_by: Some(actor),
        scheduled: None,
        parameters: json!([]),
        secrets: None,
        target: &target,
        expires_at: OffsetDateTime::now_utc() + wait,
    };
    detail["job"] = json!(db::jobs::create(&mut *conn, &new, &runs).await?);
    // In whose log it belongs, if it is about one company.
    let company = devices.first().map(|d| d.company);
    let entry = db::audit::Entry {
        actor_id: Some(actor),
        company_id: company.filter(|c| devices.iter().all(|d| d.company == *c)),
        action: by.audited,
        resource_type: "job",
        resource_id: Some(id.as_uuid()),
        ip: by.ip,
        detail,
    };
    db::audit::record(&mut *conn, &entry).await?;
    Ok(id)
}

/// Have devices look for updates, install all they are to have, or restart.
/// Those that do not run Windows are skipped. The answer comes before any
/// device is asked.
#[utoipa::path(
    post,
    path = "/rmm/patching/jobs",
    tag = "rmm",
    operation_id = "createPatchJob",
    request_body = NewPatchJob,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "On how many devices", body = PatchJobSummary),
        (status = FORBIDDEN, description = "Needs patching.manage, or devices.manage to restart",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input, or every device would be skipped (`no_devices`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<NewPatchJob>,
) -> ApiResult<(StatusCode, axum::Json<PatchJobSummary>)> {
    let wait = validate_wait(body.wait_seconds)?;
    let delay = i32::try_from(body.delay_seconds)
        .ok()
        .filter(|_| body.delay_seconds <= MAX_DELAY)
        .ok_or_else(|| ApiError::validation("delay_seconds: must be at most an hour"))?;
    let what = match body.action {
        PatchAction::Assess => What::Assess,
        PatchAction::InstallAll => What::InstallAll,
        PatchAction::Restart => What::Restart {
            delay_seconds: delay,
        },
    };
    if delay > 0 && body.action != PatchAction::Restart {
        return Err(ApiError::validation("delay_seconds: only for restart"));
    }
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let devices = devices_for(&mut tx, &current, body.action.needs(), body.device_ids).await?;
    let mut summary = PatchJobSummary::default();
    summary.add(&rmm, &devices);
    if summary.runs == 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "no_devices",
            "None of the devices runs Windows.",
        ));
    }
    let by = By {
        current: &current,
        ip,
        audited: body.action.audited(),
    };
    let job = store(&rmm, &mut tx, &by, what, &devices, wait).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.deliver_job(job);
    Ok((StatusCode::CREATED, axum::Json(summary)))
}

/// On how many devices it would be done, and which it would skip.
#[utoipa::path(
    post,
    path = "/rmm/patching/jobs/preview",
    tag = "rmm",
    operation_id = "previewPatchJob",
    request_body = PreviewPatchJob,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "What would happen now", body = PatchJobSummary),
        (status = FORBIDDEN, description = "Needs patching.manage, or devices.manage to restart",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn preview(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Json(body): Json<PreviewPatchJob>,
) -> ApiResult<axum::Json<PatchJobSummary>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let devices = devices_for(&mut conn, &current, body.action.needs(), body.device_ids).await?;
    let mut summary = PatchJobSummary::default();
    summary.add(&rmm, &devices);
    Ok(axum::Json(summary))
}

/// Install chosen updates, also ones that are left to a person or excluded.
/// Those a device has by now, or no longer needs, are left out.
#[utoipa::path(
    post,
    path = "/rmm/updates/install",
    tag = "rmm",
    operation_id = "installUpdates",
    request_body = InstallUpdates,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "On how many devices", body = PatchJobSummary),
        (status = FORBIDDEN, description = "Needs patching.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input, or none of them is needed (`not_needed`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn install(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<InstallUpdates>,
) -> ApiResult<(StatusCode, axum::Json<PatchJobSummary>)> {
    let wait = validate_wait(body.wait_seconds)?;
    if body.updates.is_empty() || body.updates.len() > MAX_CHOSEN {
        return Err(ApiError::validation(format!(
            "updates: must be 1 to {MAX_CHOSEN}"
        )));
    }
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let ids = body.updates.iter().map(|u| u.device_id).collect();
    let devices = devices_for(&mut tx, &current, Action::PatchingRun, ids).await?;
    let chosen: Vec<(DeviceId, UpdateId)> = body
        .updates
        .iter()
        .map(|u| {
            (
                DeviceId::from_uuid(u.device_id),
                UpdateId::from_uuid(u.update_id),
            )
        })
        .collect();
    let mut needed: HashMap<DeviceId, Vec<(Uuid, i32)>> = HashMap::new();
    for (device, update) in db::updates::needed(&mut *tx, &chosen).await? {
        needed.entry(device).or_default().push(update);
    }
    // One job for the devices that are to have the same.
    let mut jobs: BTreeMap<Vec<(Uuid, i32)>, Vec<Candidate>> = BTreeMap::new();
    for d in devices {
        if let Some(updates) = needed.remove(&d.device) {
            jobs.entry(updates).or_default().push(d);
        }
    }
    let by = By {
        current: &current,
        ip,
        audited: "patching.install",
    };
    let mut summary = PatchJobSummary::default();
    let mut made = Vec::new();
    for (updates, devices) in jobs {
        summary.add(&rmm, &devices);
        let what = What::Install(updates);
        made.push(store(&rmm, &mut tx, &by, what, &devices, wait).await?);
    }
    if summary.runs == 0 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_needed",
            "None of these updates is still to be installed.",
        ));
    }
    tx.commit().await.map_err(ApiError::internal)?;
    for job in made {
        rmm.deliver_job(job);
    }
    Ok((StatusCode::CREATED, axum::Json(summary)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PatchOrderKind {
    Assess,
    InstallAll,
    /// Of chosen updates.
    Install,
    Restart,
}

/// Something a person had a device do about its updates.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchOrderView {
    pub id: Uuid,
    pub kind: PatchOrderKind,
    /// How many updates were chosen; 0 unless `install`.
    pub updates: usize,
    /// Of a restart.
    pub delay_seconds: i32,
    pub status: RunStatusView,
    /// Why it was skipped, failed or cancelled; empty otherwise.
    pub reason: String,
    pub cancel_requested: bool,
    #[schema(required = true)]
    pub started_by: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub finished_at: Option<OffsetDateTime>,
}

impl PatchOrderView {
    fn new(o: db::jobs::Order) -> Option<Self> {
        let (kind, updates, delay_seconds) = match o.what {
            What::Task { .. } => return None,
            What::Assess => (PatchOrderKind::Assess, 0, 0),
            What::InstallAll => (PatchOrderKind::InstallAll, 0, 0),
            What::Install(updates) => (PatchOrderKind::Install, updates.len(), 0),
            What::Restart { delay_seconds } => (PatchOrderKind::Restart, 0, delay_seconds),
        };
        Some(Self {
            id: o.run.as_uuid(),
            kind,
            updates,
            delay_seconds,
            status: o.status.into(),
            reason: o.reason,
            cancel_requested: o.cancel_requested,
            started_by: o.started_by,
            created_at: o.created_at,
            finished_at: o.finished_at,
        })
    }
}

/// The latest orders of a device, the newest first.
pub(crate) async fn latest(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    device: DeviceId,
) -> Result<Vec<PatchOrderView>, db::Error> {
    let only = current.companies();
    let orders = db::jobs::orders_of_device(conn, device, only.as_deref(), LATEST).await?;
    Ok(orders.into_iter().filter_map(PatchOrderView::new).collect())
}

/// Call off what a device was to do. An update that is being installed is
/// finished first.
#[utoipa::path(
    post,
    path = "/rmm/patching/runs/{id}/cancel",
    tag = "rmm",
    operation_id = "cancelPatchRun",
    params(("id" = Uuid, Path, description = "Id of the order")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Called off, or over already"),
        (status = FORBIDDEN, description = "Needs patching.manage, or devices.manage for a restart",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such order",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn cancel(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let none = || ApiError::not_found("No such order.");
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let order = db::jobs::order(&mut *tx, RunId::from_uuid(id))
        .await
        .map_err(|e| match e {
            db::Error::NotFound => none(),
            other => other.into(),
        })?;
    let action = match order.what {
        What::Restart { .. } => Action::DeviceRestart,
        _ => Action::PatchingRun,
    };
    authorize_in(&current, action, order.company, none)?;
    let reason = format!("cancelled by {}", who(&current));
    let changed = db::jobs::cancel(&mut tx, Stop::Run(order.run), None, &reason).await?;
    if !changed.is_empty() {
        let entry = db::audit::Entry {
            actor_id: Some(current.user().id),
            company_id: Some(order.company),
            action: "patching.cancel",
            resource_type: "job",
            resource_id: Some(order.job.as_uuid()),
            ip,
            detail: json!({
                "job": order.job_short_id,
                "run": order.run,
                "kind": order.what.kind(),
                "device": order.device,
                "device_name": order.device_name,
            }),
        };
        db::audit::record(&mut *tx, &entry).await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.runs_changed(&changed);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstallResult {
    Succeeded,
    Failed,
}

/// An install that ended.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpdateInstallView {
    pub id: Uuid,
    pub update_id: Uuid,
    #[schema(required = true)]
    pub kb: Option<i32>,
    pub title: String,
    pub classification: Classification,
    pub severity: String,
    pub support_url: String,
    pub device_id: Uuid,
    pub device_short_id: i64,
    pub device_name: String,
    pub device_archived: bool,
    /// Where the device was then.
    pub company: DeviceCompany,
    pub site_name: String,
    pub installed_by: UpdateInstalledBy,
    /// The person, if it was one.
    #[schema(required = true)]
    pub installer: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub finished_at: OffsetDateTime,
    pub result: InstallResult,
    /// The system's own code.
    #[schema(required = true)]
    pub error_code: Option<i32>,
    pub error: String,
    pub restart_needed: bool,
    /// It needed a restart, and the device has restarted since.
    pub restarted: bool,
}

impl UpdateInstallView {
    fn new(r: db::updates::HistoryRow) -> Result<Self, db::Error> {
        Ok(Self {
            id: r.id,
            update_id: r.update_id,
            kb: r.kb,
            title: r.title,
            classification: read_classification(&r.classification)?,
            severity: r.severity,
            support_url: r.support_url,
            device_id: r.device_id,
            device_short_id: r.device_short_id,
            device_name: r.device_name,
            device_archived: r.device_archived,
            company: DeviceCompany {
                id: r.company_id,
                short_id: r.company_short_id,
                name: r.company_name,
            },
            site_name: r.site_name,
            installed_by: read_installed_by(&r.installed_by),
            installer: r.installer,
            started_at: r.started_at,
            finished_at: r.finished_at,
            result: if r.result == "succeeded" {
                InstallResult::Succeeded
            } else {
                InstallResult::Failed
            },
            error_code: r.error_code,
            error: r.error,
            restart_needed: r.restart_needed,
            restarted: r.restarted,
        })
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UpdateInstallPage {
    pub items: Vec<UpdateInstallView>,
    /// How many match.
    pub matching: i64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UpdateHistoryParams {
    /// Words that must each appear in the KB number, the title or the name of
    /// the device.
    pub q: Option<String>,
    /// Finished at or after this time.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub from: Option<OffsetDateTime>,
    /// Finished before this time.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub to: Option<OffsetDateTime>,
    pub company_id: Option<Uuid>,
    pub site_id: Option<Uuid>,
    pub device_id: Option<Uuid>,
    #[param(inline)]
    pub result: Option<InstallResult>,
    #[param(inline)]
    pub installed_by: Option<UpdateInstalledBy>,
    /// Any of these, separated by commas, such as security_updates.
    pub classification: Option<String>,
    /// Any of these, separated by commas, such as Critical.
    pub severity: Option<String>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

/// List what was installed on the devices of your companies, the newest
/// first. Kept for a year.
#[utoipa::path(
    get,
    path = "/rmm/update-history",
    tag = "rmm",
    operation_id = "listUpdateHistory",
    params(UpdateHistoryParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of installs", body = UpdateInstallPage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn history(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<UpdateHistoryParams>,
) -> ApiResult<axum::Json<UpdateInstallPage>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let only = current.companies();
    let classifications = several(
        "classification",
        params.classification.as_deref(),
        Classification::parse,
    )?;
    let severities = severities(params.severity.as_deref())?;
    let page = page(true, params.offset, params.limit)?;
    let filter = HistoryFilter {
        on: db::updates::Filter {
            only: only.as_deref(),
            company: params.company_id.map(CompanyId::from_uuid),
            site: params.site_id.map(SiteId::from_uuid),
            device: params.device_id.map(DeviceId::from_uuid),
            device_type: None,
            search: params.q.as_deref().unwrap_or_default(),
            statuses: &[],
            classifications: &classifications,
            severities: &severities,
        },
        from: params.from,
        to: params.to,
        succeeded: params.result.map(|r| r == InstallResult::Succeeded),
        by_policy: params
            .installed_by
            .map(|b| matches!(b, UpdateInstalledBy::Policy)),
    };
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    check_place(&mut conn, &current, params.company_id, params.device_id).await?;
    let (rows, matching) = db::updates::history(&mut conn, &filter, page).await?;
    let items: Result<_, _> = rows.into_iter().map(UpdateInstallView::new).collect();
    Ok(axum::Json(UpdateInstallPage {
        items: items?,
        matching,
    }))
}
