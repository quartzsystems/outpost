// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Devices: list, get, rename, move, archive.

use authz::{Action, Resource};
use axum::extract::State;
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::{Agents, DeviceChange, DeviceEvent},
    extract::{Json, Path, Query},
};
use model::{AgentKind, AgentSeen, CompanyId, Device, DeviceId, OffsetDateTime, SiteId};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    policies::{NamedView, SeverityView},
};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

macro_rules! view_enum {
    ($(#[$doc:meta])* $name:ident from $model:ident { $($variant:ident),+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }

        impl From<model::$model> for $name {
            fn from(v: model::$model) -> Self {
                match v { $(model::$model::$variant => Self::$variant),+ }
            }
        }

        impl From<$name> for model::$model {
            fn from(v: $name) -> Self {
                match v { $($name::$variant => Self::$variant),+ }
            }
        }
    };
}

pub(crate) use view_enum;

view_enum!(
    /// The operating system's family.
    OsFamilyView from OsFamily { Windows, Macos, Linux }
);
view_enum!(DeviceTypeView from DeviceType { Desktop, Server });
view_enum!(
    /// `rmm` is `outpost-agent`, `remote` is `outpost-remote-agent`.
    AgentView from AgentKind { Rmm, Remote }
);

/// The company a device belongs to.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceCompany {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

/// The site a device belongs to.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSite {
    pub id: Uuid,
    pub name: String,
}

/// One of a device's two agents.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentState {
    /// Connected and heard from within the last 30 seconds.
    pub online: bool,
    #[schema(required = true)]
    pub version: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub first_seen_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub last_seen_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceAgents {
    /// `outpost-agent`: whether it is online is whether the device is.
    pub rmm: AgentState,
    /// `outpost-remote-agent`.
    pub remote: AgentState,
}

/// The package and policies that apply to a device, and what its agents say of
/// them. The id, name and version are of the Endpoint policy.
#[derive(Debug, Serialize, ToSchema)]
pub struct DevicePolicyView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
    pub version: i64,
    /// The update policy for its type; null when its package has none.
    #[schema(required = true)]
    pub updates: Option<NamedView>,
    /// The package of its site.
    pub package: NamedView,
    /// The site has none of its own: this is the default.
    pub package_is_default: bool,
    /// The version `outpost-agent` runs; null until it has said.
    #[schema(required = true)]
    pub rmm_version: Option<i64>,
    /// The version `outpost-remote-agent` runs; null until it has said.
    #[schema(required = true)]
    pub remote_version: Option<i64>,
    /// Remote Access as `outpost-remote-agent` has it; null until it has said.
    #[schema(required = true)]
    pub remote_access: Option<bool>,
    /// Whether the policy lets terminals open.
    pub terminal: bool,
}

/// How a device stands with the updates of its system.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DevicePatchingView {
    /// Whether Outpost can work with them; null until the device has said.
    #[schema(required = true)]
    pub available: Option<bool>,
    /// Of the updates its policy covers.
    pub installed: i32,
    pub pending: i32,
    pub missing: i32,
    /// Installed as a percentage of the three; null when there are none.
    #[schema(required = true)]
    pub compliance: Option<i32>,
    /// Since when it waits for a restart; null when it does not.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub restart_pending_since: Option<OffsetDateTime>,
    /// The last assessment that worked.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub assessed_at: Option<OffsetDateTime>,
}

impl From<model::DevicePatching> for DevicePatchingView {
    fn from(p: model::DevicePatching) -> Self {
        Self {
            available: p.available,
            installed: p.installed,
            pending: p.pending,
            missing: p.missing,
            compliance: p.compliance(),
            restart_pending_since: p.restart_pending_since,
            assessed_at: p.assessed_at,
        }
    }
}

/// A device's open alerts.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceAlerts {
    pub open: i64,
    /// The worst severity among them; null when there are none.
    #[schema(required = true)]
    pub worst: Option<SeverityView>,
}

/// A managed device.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/devices/123456789`.
    pub short_id: i64,
    /// Its own host name.
    pub name: String,
    /// What people call it; changing it never changes `name`.
    pub friendly_name: String,
    pub company: DeviceCompany,
    pub site: DeviceSite,
    pub os_family: OsFamilyView,
    pub os_name: String,
    pub os_version: String,
    pub arch: String,
    pub device_type: DeviceTypeView,
    pub is_virtual: bool,
    /// The user at the console, or the last one there; null when unknown.
    #[schema(required = true)]
    pub last_user: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub last_restart: Option<OffsetDateTime>,
    pub agents: DeviceAgents,
    /// The address its agents last connected from.
    #[schema(required = true)]
    pub last_ip: Option<String>,
    /// How many seconds its clock was ahead of the server's when it last
    /// connected, negative when behind; null when unknown. What it dates is
    /// corrected when this is more than 30.
    #[schema(required = true)]
    pub clock_offset: Option<i32>,
    pub policy: DevicePolicyView,
    pub patching: DevicePatchingView,
    pub alerts: DeviceAlerts,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Set when the device is archived: its agents are refused.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub archived_at: Option<OffsetDateTime>,
}

impl DeviceView {
    pub fn new(d: Device, agents: &Agents) -> Self {
        let state = |kind: AgentKind, seen: AgentSeen| AgentState {
            online: d.archived_at.is_none() && agents.is_online(d.id, kind),
            version: seen.version,
            first_seen_at: seen.first_seen_at,
            last_seen_at: seen.last_seen_at,
        };
        Self {
            id: d.id.as_uuid(),
            short_id: d.short_id,
            company: DeviceCompany {
                id: d.company_id.as_uuid(),
                short_id: d.company_short_id,
                name: d.company_name,
            },
            site: DeviceSite {
                id: d.site_id.as_uuid(),
                name: d.site_name,
            },
            friendly_name: d.friendly_name,
            agents: DeviceAgents {
                rmm: state(AgentKind::Rmm, d.rmm),
                remote: state(AgentKind::Remote, d.remote),
            },
            name: d.facts.host_name,
            os_family: d.facts.os_family.into(),
            os_name: d.facts.os_name,
            os_version: d.facts.os_version,
            arch: d.facts.arch,
            device_type: d.facts.device_type.into(),
            is_virtual: d.facts.is_virtual,
            last_user: d.facts.last_user,
            last_restart: d.facts.last_restart,
            last_ip: d.last_ip,
            clock_offset: d.clock_offset,
            policy: DevicePolicyView {
                id: d.policy.policy.id.as_uuid(),
                short_id: d.policy.policy.short_id,
                name: d.policy.policy.name,
                version: d.policy.version,
                updates: d.policy.updates.map(Into::into),
                package: d.policy.package.into(),
                package_is_default: d.policy.package_is_default,
                rmm_version: d.policy.rmm_version,
                remote_version: d.policy.remote_version,
                remote_access: d.policy.remote_access,
                terminal: d.policy.terminal,
            },
            patching: d.patching.into(),
            alerts: DeviceAlerts {
                open: d.open_alerts,
                worst: d.worst_alert.map(Into::into),
            },
            created_at: d.created_at,
            updated_at: d.updated_at,
            archived_at: d.archived_at,
        }
    }
}

/// One page of devices.
#[derive(Debug, Serialize, ToSchema)]
pub struct DevicePage {
    pub items: Vec<DeviceView>,
    /// How many devices match the search.
    pub matching: i64,
    /// How many there are without it.
    pub total: i64,
}

/// The column to sort by.
#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSortBy {
    #[default]
    Name,
    FriendlyName,
    DeviceType,
    Company,
    Site,
    LastUser,
    LastRestart,
    Os,
    /// By the worst severity, then how many are open.
    Alerts,
    Compliance,
    /// By how many updates are pending.
    Pending,
    Missing,
    /// By since when.
    RestartPending,
    LastAssessed,
    UpdatePolicy,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeviceListParams {
    /// Only devices of this company.
    pub company_id: Option<Uuid>,
    /// Only devices in this group.
    pub group_id: Option<Uuid>,
    /// Words that must each appear in the name or friendly name.
    pub q: Option<String>,
    /// Sort column (default name).
    #[param(inline)]
    pub sort: Option<DeviceSortBy>,
    /// Sort order (default asc).
    #[param(inline)]
    pub order: Option<DeviceSortOrder>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

pub fn no_such_device() -> ApiError {
    ApiError::not_found("No such device.")
}

/// Checks `action` on a company: one the actor cannot access does not exist
/// for them, and nothing in it does.
pub fn authorize_in(
    current: &CurrentSession,
    action: Action,
    company: CompanyId,
    missing: impl Fn() -> ApiError,
) -> ApiResult<()> {
    current
        .authorize(Action::CompanyRead, Resource::Company(company))
        .map_err(|_| missing())?;
    current.authorize(action, Resource::Company(company))
}

/// List devices across every company you can access, a page at a time.
/// Archived ones are left out.
#[utoipa::path(
    get,
    path = "/rmm/devices",
    tag = "rmm",
    operation_id = "listDevices",
    params(DeviceListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of devices", body = DevicePage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or group",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<DeviceListParams>,
) -> ApiResult<axum::Json<DevicePage>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    let company = params.company_id.map(CompanyId::from_uuid);
    if let Some(company) = company {
        authorize_in(&current, Action::DeviceRead, company, || {
            ApiError::not_found("No such company.")
        })?;
    }
    use db::devices::Sort;
    let only = current.companies();
    let search = params.q.unwrap_or_default();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let group = match params.group_id {
        Some(id) => Some(
            crate::groups::visible(&mut conn, &current, &id.to_string())
                .await?
                .id,
        ),
        None => None,
    };
    let page = db::devices::list(
        &mut conn,
        &db::devices::ListQuery {
            only: only.as_deref(),
            company,
            group,
            search: &search,
            sort: match params.sort.unwrap_or_default() {
                DeviceSortBy::Name => Sort::Name,
                DeviceSortBy::FriendlyName => Sort::FriendlyName,
                DeviceSortBy::DeviceType => Sort::DeviceType,
                DeviceSortBy::Company => Sort::Company,
                DeviceSortBy::Site => Sort::Site,
                DeviceSortBy::LastUser => Sort::LastUser,
                DeviceSortBy::LastRestart => Sort::LastRestart,
                DeviceSortBy::Os => Sort::Os,
                DeviceSortBy::Alerts => Sort::Alerts,
                DeviceSortBy::Compliance => Sort::Compliance,
                DeviceSortBy::Pending => Sort::Pending,
                DeviceSortBy::Missing => Sort::Missing,
                DeviceSortBy::RestartPending => Sort::RestartPending,
                DeviceSortBy::LastAssessed => Sort::Assessed,
                DeviceSortBy::UpdatePolicy => Sort::UpdatePolicy,
            },
            descending: matches!(params.order, Some(DeviceSortOrder::Desc)),
            offset: i64::from(params.offset.unwrap_or(0)),
            limit: i64::from(limit),
        },
    )
    .await?;
    Ok(axum::Json(DevicePage {
        items: page
            .devices
            .into_iter()
            .map(|d| DeviceView::new(d, &rmm.agents))
            .collect(),
        matching: page.matching,
        total: page.total,
    }))
}

/// Reads a device id from the path: its id or its short id.
async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<DeviceId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(DeviceId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_device())?;
    db::devices::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

/// A device the actor may see, by id or short id.
pub(crate) async fn readable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<Device> {
    let id = resolve(conn, id).await?;
    let device = db::devices::get(&mut *conn, id).await.map_err(missing)?;
    authorize_in(
        current,
        Action::DeviceRead,
        device.company_id,
        no_such_device,
    )?;
    Ok(device)
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_device(),
        other => other.into(),
    }
}

/// Get one device, by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}",
    tag = "rmm",
    operation_id = "getDevice",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The device", body = DeviceView),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceView>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    Ok(axum::Json(DeviceView::new(device, &rmm.agents)))
}

/// Partial update: omitted fields are unchanged.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateDevice {
    pub friendly_name: Option<String>,
    /// Another site of the same company.
    pub site_id: Option<Uuid>,
}

fn audit<'a>(
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    action: &'a str,
    device: &Device,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: Some(device.company_id),
        action,
        resource_type: "device",
        resource_id: Some(device.id.as_uuid()),
        ip,
        detail,
    }
}

pub(crate) fn not_archived(device: &Device) -> ApiResult<()> {
    if device.archived_at.is_some() {
        return Err(ApiError::conflict(
            "archived",
            "Archived devices cannot be changed.",
        ));
    }
    Ok(())
}

/// Change a device's friendly name, or move it to another site.
#[utoipa::path(
    patch,
    path = "/rmm/devices/{id}",
    tag = "rmm",
    operation_id = "updateDevice",
    params(("id" = String, Path, description = "Device id or short id")),
    request_body = UpdateDevice,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The device as saved", body = DeviceView),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The device is archived",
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
    Json(body): Json<UpdateDevice>,
) -> ApiResult<axum::Json<DeviceView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let before = db::devices::get_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    authorize_in(
        &current,
        Action::DeviceUpdate,
        before.company_id,
        no_such_device,
    )?;
    not_archived(&before)?;
    let name = body
        .friendly_name
        .as_deref()
        .map(model::friendly_name)
        .transpose()?;

    let mut changes = serde_json::Map::new();
    if let Some(name) = name.filter(|n| *n != before.friendly_name) {
        db::devices::set_friendly_name(&mut *tx, id, &name).await?;
        changes.insert(
            "friendly_name".into(),
            serde_json::json!({ "from": before.friendly_name, "to": name }),
        );
    }
    let site = body.site_id.map(SiteId::from_uuid);
    if let Some(site) = site.filter(|s| *s != before.site_id) {
        db::devices::set_site(&mut tx, id, before.company_id, site)
            .await
            .map_err(|e| match e {
                db::Error::Invalid(_) => {
                    ApiError::validation("site_id: must be another site of the device's company")
                }
                other => other.into(),
            })?;
    }
    let after = db::devices::get(&mut *tx, id).await?;
    if after.site_id != before.site_id {
        changes.insert(
            "site".into(),
            serde_json::json!({ "from": before.site_name, "to": after.site_name }),
        );
    }
    let moved = after.site_id != before.site_id;
    // Another site may mean another policy.
    let closed = if moved {
        db::alerts::close_removed(&mut tx).await?
    } else {
        Vec::new()
    };
    let changed = !changes.is_empty();
    if changed {
        let entry = audit(
            &current,
            ip,
            "device.update",
            &after,
            serde_json::Value::Object(changes),
        );
        db::audit::record(&mut *tx, &entry).await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    if moved {
        rmm.agents.send_policies(&[id]).await?;
        rmm.tell_of_alerts(&closed).await?;
    }
    if changed {
        rmm.updated(after.clone());
    }
    Ok(axum::Json(DeviceView::new(after, &rmm.agents)))
}

/// Archive a device. Its agents are disconnected and refused from then on.
#[utoipa::path(
    post,
    path = "/rmm/devices/{id}/archive",
    tag = "rmm",
    operation_id = "archiveDevice",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The archived device", body = DeviceView),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Already archived",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn archive(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceView>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let device = db::devices::get_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    authorize_in(
        &current,
        Action::DeviceArchive,
        device.company_id,
        no_such_device,
    )?;
    not_archived(&device)?;
    db::devices::archive(&mut *tx, id).await?;
    let closed = db::alerts::close_archived(&mut tx, id).await?;
    let stopped = db::jobs::cancel(
        &mut tx,
        db::jobs::Stop::Device(id),
        None,
        "the device was archived",
    )
    .await?;
    let detail = serde_json::json!({
        "name": device.facts.host_name,
        "friendly_name": device.friendly_name,
    });
    db::audit::record(
        &mut *tx,
        &audit(&current, ip, "device.archive", &device, detail),
    )
    .await?;
    let device = db::devices::get(&mut *tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;

    rmm.stop_runs(id, stopped.iter().map(|c| c.run.run));
    rmm.runs_changed(&stopped);
    rmm.terminals.end_of_device(id, "the device was archived");
    rmm.agents.revoke(id);
    rmm.tell_of_alerts(&closed).await?;
    rmm.agents.publish(DeviceEvent {
        company_id: device.company_id,
        device_id: id,
        change: DeviceChange::Removed,
    });
    Ok(axum::Json(DeviceView::new(device, &rmm.agents)))
}

impl Rmm {
    /// [`updated`](Self::updated), for devices whose policy or alerts changed.
    pub(crate) async fn devices_changed(&self, devices: &[DeviceId]) -> Result<(), db::Error> {
        for device in db::devices::get_many(&self.pool, devices).await? {
            if device.archived_at.is_none() {
                self.updated(device);
            }
        }
        Ok(())
    }

    /// Tells whoever is watching what a device looks like now.
    pub(crate) fn updated(&self, device: Device) {
        self.agents.publish(DeviceEvent {
            company_id: device.company_id,
            device_id: device.id,
            change: DeviceChange::Updated(std::sync::Arc::new(device)),
        });
    }
}
