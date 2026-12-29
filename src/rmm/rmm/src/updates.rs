// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updates on devices: listed per device and across all of them, and how one
//! device stands.

use authz::{Action, Resource};
use axum::extract::State;
use db::updates::{Filter, Page, Sort};
use http::{
    ApiError, ApiResult, CurrentSession, Problem,
    extract::{Path, Query},
};
use model::{AgentKind, CompanyId, DeviceId, OffsetDateTime, SiteId};
use patching::{Classification, Status};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{DeviceCompany, DeviceSortOrder, DeviceTypeView, authorize_in, readable},
    patch_jobs::{PatchOrderView, latest},
    patching::UpdateProgressView,
    policies::NamedView,
};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;
const MAX_SEVERITIES: usize = 10;

/// How an update stands on a device. `pending`: it waits for its next span,
/// or for a restart. `missing`: a span to install it in has passed.
/// `not_deployed`: left to a person. `excluded`: named by an exclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    Installed,
    Pending,
    Missing,
    NotDeployed,
    Excluded,
}

impl From<Status> for UpdateStatus {
    fn from(s: Status) -> Self {
        match s {
            Status::Installed => Self::Installed,
            Status::Pending => Self::Pending,
            Status::Missing => Self::Missing,
            Status::NotDeployed => Self::NotDeployed,
            Status::Excluded => Self::Excluded,
        }
    }
}

/// What installed an update: its device's policy, or a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateInstalledBy {
    Policy,
    Manual,
}

/// An update on a device.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceUpdateView {
    /// Of the update.
    pub id: Uuid,
    /// Null if it has no KB number.
    #[schema(required = true)]
    pub kb: Option<i32>,
    pub title: String,
    pub classification: Classification,
    /// Such as "Critical"; empty if its maker gave none.
    pub severity: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub released_at: Option<OffsetDateTime>,
    pub support_url: String,
    pub status: UpdateStatus,
    #[serde(with = "time::serde::rfc3339")]
    pub status_since: OffsetDateTime,
    /// Installed, but for a restart.
    pub restart_needed: bool,
    /// The device does not have it, so a person may have it installed.
    pub installable: bool,
    /// Null until Outpost installed it.
    #[schema(required = true)]
    pub installed_by: Option<UpdateInstalledBy>,
    /// The person, if it was one.
    #[schema(required = true)]
    pub installer: Option<String>,
    /// When it last failed; null if the last try did not.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub failed_at: Option<OffsetDateTime>,
    #[schema(required = true)]
    pub error_code: Option<i32>,
    pub error: String,
    /// The exclusions that name it.
    pub excluded_by: Vec<String>,
    pub device_id: Uuid,
    pub device_short_id: i64,
    pub device_name: String,
    pub device_friendly_name: String,
    pub company: DeviceCompany,
    pub site_name: String,
}

fn corrupt(what: &str, text: &str) -> db::Error {
    db::Error::Corrupt(format!("{what} {text}"))
}

pub(crate) fn read_classification(text: &str) -> Result<Classification, db::Error> {
    Classification::parse(text).ok_or_else(|| corrupt("classification", text))
}

pub(crate) fn read_installed_by(text: &str) -> UpdateInstalledBy {
    if text == "policy" {
        UpdateInstalledBy::Policy
    } else {
        UpdateInstalledBy::Manual
    }
}

impl DeviceUpdateView {
    fn new(r: db::updates::Row) -> Result<Self, db::Error> {
        Ok(Self {
            id: r.update_id,
            kb: r.kb,
            title: r.title,
            classification: read_classification(&r.classification)?,
            severity: r.severity,
            released_at: r.released_at,
            support_url: r.support_url,
            status: Status::parse(&r.status)
                .ok_or_else(|| corrupt("status", &r.status))?
                .into(),
            status_since: r.status_since,
            restart_needed: r.state == "restart_needed",
            installable: r.state == "needed",
            installed_by: r.installed_by.as_deref().map(read_installed_by),
            installer: r.installer,
            failed_at: r.failed_at,
            error_code: r.error_code,
            error: r.error,
            excluded_by: r.excluded_by,
            device_id: r.device_id,
            device_short_id: r.device_short_id,
            device_name: r.device_name,
            device_friendly_name: r.device_friendly_name,
            company: DeviceCompany {
                id: r.company_id,
                short_id: r.company_short_id,
                name: r.company_name,
            },
            site_name: r.site_name,
        })
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceUpdatePage {
    pub items: Vec<DeviceUpdateView>,
    /// How many match.
    pub matching: i64,
}

/// An update, and on how many devices it stands how.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpdateView {
    pub id: Uuid,
    #[schema(required = true)]
    pub kb: Option<i32>,
    pub title: String,
    pub classification: Classification,
    pub severity: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub released_at: Option<OffsetDateTime>,
    pub support_url: String,
    pub devices: UpdateCountsView,
}

/// How many there are in each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct UpdateCountsView {
    pub installed: i64,
    pub pending: i64,
    pub missing: i64,
    pub not_deployed: i64,
    pub excluded: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UpdatePage {
    pub items: Vec<UpdateView>,
    pub matching: i64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSortBy {
    /// Since when it stands as it does.
    #[default]
    Since,
    Kb,
    Title,
    Device,
    Company,
    Site,
    Status,
    Classification,
    Severity,
    InstalledBy,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UpdateListParams {
    /// Words that must each appear in the KB number, the title or the name of
    /// the device.
    pub q: Option<String>,
    pub company_id: Option<Uuid>,
    pub site_id: Option<Uuid>,
    pub device_id: Option<Uuid>,
    #[param(inline)]
    pub device_type: Option<DeviceTypeView>,
    /// Any of these, separated by commas: installed, pending, missing,
    /// not_deployed, excluded (default all).
    pub status: Option<String>,
    /// Any of these, separated by commas, such as security_updates.
    pub classification: Option<String>,
    /// Any of these, separated by commas, such as Critical.
    pub severity: Option<String>,
    /// Sort column (default since). Not for updates by themselves: those
    /// missing on the most devices are first.
    #[param(inline)]
    pub sort: Option<UpdateSortBy>,
    /// Sort order (default desc).
    #[param(inline)]
    pub order: Option<DeviceSortOrder>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

pub(crate) fn several<T>(
    name: &str,
    text: Option<&str>,
    read: impl Fn(&str) -> Option<T>,
) -> ApiResult<Vec<T>> {
    text.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| read(v).ok_or_else(|| ApiError::bad_request(format!("{name}: no such one: {v}"))))
        .collect()
}

pub(crate) fn severities(text: Option<&str>) -> ApiResult<Vec<String>> {
    let severities = several("severity", text, |s| Some(s.to_owned()))?;
    if severities.len() > MAX_SEVERITIES {
        return Err(ApiError::bad_request("severity: too many"));
    }
    Ok(severities)
}

pub(crate) fn page(descending: bool, offset: Option<u32>, limit: Option<u32>) -> ApiResult<Page> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    Ok(Page {
        descending,
        offset: offset.unwrap_or(0).into(),
        limit: limit.into(),
    })
}

/// The company and device somebody asks for must be there for them.
pub(crate) async fn check_place(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    company: Option<Uuid>,
    device: Option<Uuid>,
) -> ApiResult<()> {
    if let Some(company) = company {
        authorize_in(
            current,
            Action::DeviceRead,
            CompanyId::from_uuid(company),
            || ApiError::not_found("No such company."),
        )?;
    }
    if let Some(device) = device {
        readable(conn, current, &device.to_string()).await?;
    }
    Ok(())
}

/// What the parameters say, with room for what a filter borrows.
struct Asked {
    only: Option<Vec<CompanyId>>,
    statuses: Vec<Status>,
    classifications: Vec<Classification>,
    severities: Vec<String>,
}

impl Asked {
    fn new(current: &CurrentSession, p: &UpdateListParams) -> ApiResult<Self> {
        Ok(Self {
            only: current.companies(),
            statuses: several("status", p.status.as_deref(), Status::parse)?,
            classifications: several(
                "classification",
                p.classification.as_deref(),
                Classification::parse,
            )?,
            severities: severities(p.severity.as_deref())?,
        })
    }

    fn filter<'a>(&'a self, p: &'a UpdateListParams) -> Filter<'a> {
        Filter {
            only: self.only.as_deref(),
            company: p.company_id.map(CompanyId::from_uuid),
            site: p.site_id.map(SiteId::from_uuid),
            device: p.device_id.map(DeviceId::from_uuid),
            device_type: p.device_type.map(Into::into),
            search: p.q.as_deref().unwrap_or_default(),
            statuses: &self.statuses,
            classifications: &self.classifications,
            severities: &self.severities,
        }
    }
}

/// List updates on the devices you may see, one row for each device that
/// needs or has one, a page at a time.
#[utoipa::path(
    get,
    path = "/rmm/updates",
    tag = "rmm",
    operation_id = "listUpdates",
    params(UpdateListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of updates on devices", body = DeviceUpdatePage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<UpdateListParams>,
) -> ApiResult<axum::Json<DeviceUpdatePage>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let asked = Asked::new(&current, &params)?;
    let descending = !matches!(params.order, Some(DeviceSortOrder::Asc));
    let page = page(descending, params.offset, params.limit)?;
    let sort = match params.sort.unwrap_or_default() {
        UpdateSortBy::Since => Sort::Since,
        UpdateSortBy::Kb => Sort::Kb,
        UpdateSortBy::Title => Sort::Title,
        UpdateSortBy::Device => Sort::Device,
        UpdateSortBy::Company => Sort::Company,
        UpdateSortBy::Site => Sort::Site,
        UpdateSortBy::Status => Sort::Status,
        UpdateSortBy::Classification => Sort::Classification,
        UpdateSortBy::Severity => Sort::Severity,
        UpdateSortBy::InstalledBy => Sort::InstalledBy,
    };
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    check_place(&mut conn, &current, params.company_id, params.device_id).await?;
    let (rows, matching) = db::updates::list(&mut conn, &asked.filter(&params), sort, page).await?;
    let items: Result<_, _> = rows.into_iter().map(DeviceUpdateView::new).collect();
    Ok(axum::Json(DeviceUpdatePage {
        items: items?,
        matching,
    }))
}

/// List updates, one row for each, with how many of the devices you may see
/// need or have it. With statuses given, those that have one of them on some
/// device.
#[utoipa::path(
    get,
    path = "/rmm/updates/grouped",
    tag = "rmm",
    operation_id = "listGroupedUpdates",
    params(UpdateListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of updates", body = UpdatePage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn grouped(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<UpdateListParams>,
) -> ApiResult<axum::Json<UpdatePage>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let asked = Asked::new(&current, &params)?;
    let page = page(true, params.offset, params.limit)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    check_place(&mut conn, &current, params.company_id, params.device_id).await?;
    let (rows, matching) = db::updates::grouped(&mut conn, &asked.filter(&params), page).await?;
    let items: Result<_, db::Error> = rows
        .into_iter()
        .map(|r| {
            Ok(UpdateView {
                id: r.id,
                kb: r.kb,
                title: r.title,
                classification: read_classification(&r.classification)?,
                severity: r.severity,
                released_at: r.released_at,
                support_url: r.support_url,
                devices: UpdateCountsView {
                    installed: r.installed,
                    pending: r.pending,
                    missing: r.missing,
                    not_deployed: r.not_deployed,
                    excluded: r.excluded,
                },
            })
        })
        .collect();
    Ok(axum::Json(UpdatePage {
        items: items?,
        matching,
    }))
}

/// How a device stands with its updates, and what is planned.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceUpdateSummary {
    /// Whether Outpost can work with this system's updates; null until the
    /// device has said.
    #[schema(required = true)]
    pub available: Option<bool>,
    /// The update policy that applies; null for none.
    #[schema(required = true)]
    pub policy: Option<NamedView>,
    /// That policy has Enable Update Automation on.
    pub automation_wanted: bool,
    /// The device goes by what applies now.
    pub applied: bool,
    /// Outpost has taken over the system's own updating.
    pub automation: bool,
    /// When it gave that back: the system manages its own updates since.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub restored_at: Option<OffsetDateTime>,
    /// Settings that something else holds, such as a domain.
    pub held: Vec<String>,
    /// Why the system's settings could not be changed, or put back; empty if
    /// they could.
    pub settings_problem: String,
    /// The last assessment that worked.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub assessed_at: Option<OffsetDateTime>,
    /// The last one, if it did not.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub assessment_failed_at: Option<OffsetDateTime>,
    #[schema(required = true)]
    pub error_code: Option<i32>,
    pub error: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub restart_pending_since: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_assessment_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_download_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_install_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_feature_install_at: Option<OffsetDateTime>,
    /// Null also while no restart is pending.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub next_restart_at: Option<OffsetDateTime>,
    pub updates: UpdateCountsView,
    /// Installed as a percentage of installed, pending and missing; null when
    /// there are none.
    #[schema(required = true)]
    pub compliance: Option<i32>,
    /// What it does now; null when nothing, or when it is not connected.
    #[schema(required = true)]
    pub progress: Option<UpdateProgressView>,
    /// What people had it do lately, the newest first; up to 10.
    pub orders: Vec<PatchOrderView>,
}

/// Get how a device stands with its updates.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/updates",
    tag = "rmm",
    operation_id = "getDeviceUpdates",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "How it stands", body = DeviceUpdateSummary),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn of_device(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceUpdateSummary>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let summary = db::updates::summary(&mut conn, device.id).await?;
    let orders = latest(&mut conn, &current, device.id).await?;
    let count = |s: Status| summary.counts.get(&s).copied().unwrap_or(0);
    let available = summary.said.as_ref().map(|s| s.available);
    let said = summary.said.unwrap_or_default();
    let online = rmm.agents.is_online(device.id, AgentKind::Rmm);
    Ok(axum::Json(DeviceUpdateSummary {
        available,
        automation_wanted: summary
            .settings
            .as_ref()
            .is_some_and(|s| s["automation"] == true),
        policy: summary.policy.map(Into::into),
        applied: summary.version > 0 && said.version == summary.version,
        automation: said.automation,
        restored_at: said.restored_at,
        held: said.held,
        settings_problem: said.settings_problem,
        assessed_at: said.assessed_at,
        assessment_failed_at: said.assessment_failed_at,
        error_code: said.error_code,
        error: said.error,
        restart_pending_since: said.restart_pending_since,
        next_assessment_at: said.next_assessment_at,
        next_download_at: said.next_download_at,
        next_install_at: said.next_install_at,
        next_feature_install_at: said.next_feature_install_at,
        next_restart_at: said.next_restart_at,
        updates: UpdateCountsView {
            installed: count(Status::Installed),
            pending: count(Status::Pending),
            missing: count(Status::Missing),
            not_deployed: count(Status::NotDeployed),
            excluded: count(Status::Excluded),
        },
        compliance: device.patching.compliance(),
        progress: rmm.updates.progress(device.id).filter(|_| online),
        orders,
    }))
}
