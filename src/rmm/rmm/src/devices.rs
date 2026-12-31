// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Devices: list, get, rename, move, archive.

use authz::{Action, Resource};
use axum::extract::State;
use db::device_list::{Filter, ListQuery, Presence, Scope, SearchField};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::{Agents, DeviceChange, DeviceEvent, RemoteUser},
    extract::{Json, Path, Query},
};
use model::{
    AgentKind, AgentSeen, ColumnTest, CompanyId, Device, DeviceColumn, DeviceId, DeviceViewId,
    OffsetDateTime, RemoteDesktopState, SiteId,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use http::devices::{authorize_in, missing, no_such_device, readable, resolve};

use crate::{
    Rmm,
    guests::HypervisorView,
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
view_enum!(
    /// A hypervisor is a server whose work is running virtual machines.
    DeviceTypeView from DeviceType { Desktop, Server, Hypervisor }
);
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

impl AgentState {
    pub fn new(d: &Device, kind: AgentKind, agents: &Agents) -> Self {
        let seen: &AgentSeen = match kind {
            AgentKind::Rmm => &d.rmm,
            AgentKind::Remote => &d.remote,
        };
        Self {
            online: d.archived_at.is_none() && agents.is_online(d.id, kind),
            version: seen.version.clone(),
            first_seen_at: seen.first_seen_at,
            last_seen_at: seen.last_seen_at,
        }
    }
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
    /// The Communicator policy; null when its package has none.
    #[schema(required = true)]
    pub communicator: Option<NamedView>,
    /// Why the device shows no icon in the tray although that policy says so;
    /// empty: it does, or it is not known.
    pub tray_problem: String,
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

/// Who has a remote desktop session with a device now.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RemoteUserView {
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub user_name: String,
}

impl From<RemoteUser> for RemoteUserView {
    fn from(r: RemoteUser) -> Self {
        Self {
            session_id: r.session.as_uuid(),
            user_id: r.user.as_uuid(),
            user_name: r.name,
        }
    }
}

/// Whether a device's screen can be shown while its remote agent is online.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteDesktopView {
    pub state: RemoteDesktopState,
    /// A session can begin: `ready` or `needs_consent`.
    pub can_begin: bool,
    /// Why none can, or what to know before one does; null if there is nothing.
    #[schema(required = true)]
    pub note: Option<String>,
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
    pub remote_desktop: RemoteDesktopView,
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
    /// Null while nobody has a remote desktop session with it.
    #[schema(required = true)]
    pub remote_user: Option<RemoteUserView>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Set when the device is archived: its agents are refused.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub archived_at: Option<OffsetDateTime>,
    /// Why, unless a person archived it by hand.
    #[schema(required = true)]
    pub archive_reason: Option<String>,
    /// Set while Outpost is to be removed from it, and after that failed.
    #[schema(required = true)]
    pub uninstall: Option<DeviceUninstallView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UninstallState {
    /// The device gets the order when it connects.
    Pending,
    /// Nothing has changed on the device.
    Failed,
}

/// An order to remove Outpost from a device.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DeviceUninstallView {
    pub state: UninstallState,
    #[serde(with = "time::serde::rfc3339")]
    pub ordered_at: OffsetDateTime,
    /// Who ordered it.
    pub user_name: String,
    /// Why it failed.
    #[schema(required = true)]
    pub reason: Option<String>,
}

impl DeviceView {
    pub fn new(d: Device, agents: &Agents) -> Self {
        let rmm = AgentState::new(&d, AgentKind::Rmm, agents);
        let remote = AgentState::new(&d, AgentKind::Remote, agents);
        Self {
            remote_user: agents.remote_user(d.id).map(Into::into),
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
            agents: DeviceAgents { rmm, remote },
            remote_desktop: RemoteDesktopView {
                state: d.remote_desktop.state,
                can_begin: d.remote_desktop.can_begin(),
                note: d.remote_desktop.note(),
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
                communicator: d.policy.communicator.map(Into::into),
                tray_problem: d.policy.tray_problem,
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
            archive_reason: d.archive_reason,
            uninstall: d.uninstall.map(|u| DeviceUninstallView {
                state: if u.failure.is_some() {
                    UninstallState::Failed
                } else {
                    UninstallState::Pending
                },
                ordered_at: u.ordered_at,
                user_name: u.user_name,
                reason: u.failure,
            }),
        }
    }
}

/// What a table can show of a device beside what [`DeviceView`] has.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceExtra {
    pub device_id: Uuid,
    /// Empty or 0 where it is not known.
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub processor: String,
    pub memory_bytes: i64,
    pub ip_addresses: Vec<String>,
    pub mac_addresses: Vec<String>,
    /// Of all volumes; null until the device has measured them.
    #[schema(required = true)]
    pub storage_bytes: Option<i64>,
    #[schema(required = true)]
    pub free_bytes: Option<i64>,
    /// The groups it is in, by name.
    pub groups: Vec<DeviceInGroup>,
    /// The one it is a virtual machine on, when Outpost knows and you may see
    /// that.
    #[schema(required = true)]
    pub hypervisor: Option<HypervisorView>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceInGroup {
    pub short_id: i64,
    pub name: String,
}

impl DeviceExtra {
    fn new(e: db::device_list::Extra, current: &CurrentSession) -> Self {
        Self {
            device_id: e.device.as_uuid(),
            manufacturer: e.manufacturer,
            model: e.model,
            serial_number: e.serial_number,
            processor: e.processor,
            memory_bytes: e.memory_bytes,
            ip_addresses: e.ip_addresses,
            mac_addresses: e.mac_addresses,
            storage_bytes: e.storage_bytes,
            free_bytes: e.free_bytes,
            groups: e
                .groups
                .into_iter()
                .map(|(short_id, name)| DeviceInGroup { short_id, name })
                .collect(),
            hypervisor: e
                .hypervisor
                .and_then(|h| HypervisorView::visible(h, current)),
        }
    }
}

/// One page of devices.
#[derive(Debug, Serialize, ToSchema)]
pub struct DevicePage {
    pub items: Vec<DeviceView>,
    /// More about the same devices, when `extras` asked for it.
    pub extras: Vec<DeviceExtra>,
    /// How many devices match the search.
    pub matching: i64,
    /// How many there are without it.
    pub total: i64,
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
    /// Words that must each appear in one of: company, site, last user, name,
    /// friendly name, serial number, IP or MAC address, operating system,
    /// manufacturer and model.
    pub q: Option<String>,
    /// Only devices with the text of `found` in this field.
    pub found_in: Option<DeviceSearchField>,
    pub found: Option<String>,
    /// These five as `searchDevices` suggests them. Unlike `company_id`, they
    /// leave `total` as it is.
    pub in_company: Option<Uuid>,
    pub site_id: Option<Uuid>,
    pub last_user: Option<String>,
    pub os: Option<String>,
    pub model: Option<String>,
    /// Sort column (default name).
    pub sort: Option<DeviceColumn>,
    /// Sort order (default asc).
    #[param(inline)]
    pub order: Option<DeviceSortOrder>,
    /// Only devices that meet the conditions of this view, one of your own.
    pub view: Option<Uuid>,
    /// Say more about each device, in `extras` (default false).
    pub extras: Option<bool>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

/// The most of each field that a search suggests.
const SUGGESTED: i64 = 5;
/// Shorter texts suggest nothing.
const SHORTEST_SEARCH: usize = 2;
const LONGEST_SEARCH: usize = 200;

/// What devices are searched by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSearchField {
    Company,
    Site,
    LastUser,
    /// Its name or friendly name.
    Device,
    SerialNumber,
    /// An IP or MAC address.
    Address,
    /// The operating system's name and version.
    Os,
    /// Manufacturer and model.
    Model,
}

impl From<DeviceSearchField> for SearchField {
    fn from(f: DeviceSearchField) -> Self {
        match f {
            DeviceSearchField::Company => Self::Company,
            DeviceSearchField::Site => Self::Site,
            DeviceSearchField::LastUser => Self::LastUser,
            DeviceSearchField::Device => Self::Device,
            DeviceSearchField::SerialNumber => Self::SerialNumber,
            DeviceSearchField::Address => Self::Address,
            DeviceSearchField::Os => Self::Os,
            DeviceSearchField::Model => Self::Model,
        }
    }
}

impl From<SearchField> for DeviceSearchField {
    fn from(f: SearchField) -> Self {
        match f {
            SearchField::Company => Self::Company,
            SearchField::Site => Self::Site,
            SearchField::LastUser => Self::LastUser,
            SearchField::Device => Self::Device,
            SearchField::SerialNumber => Self::SerialNumber,
            SearchField::Address => Self::Address,
            SearchField::Os => Self::Os,
            SearchField::Model => Self::Model,
        }
    }
}

/// Text as a search takes it.
fn searched(text: Option<String>) -> String {
    text.unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(LONGEST_SEARCH)
        .collect()
}

/// Which devices a table is about: the company must be one the user can
/// access, and the group one they can see.
async fn scoped<'a>(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    only: Option<&'a [CompanyId]>,
    company: Option<Uuid>,
    group: Option<Uuid>,
) -> ApiResult<Scope<'a>> {
    let company = company.map(CompanyId::from_uuid);
    if let Some(company) = company {
        authorize_in(current, Action::DeviceRead, company, || {
            ApiError::not_found("No such company.")
        })?;
    }
    let group = match group {
        Some(id) => Some(
            crate::groups::visible(conn, current, &id.to_string())
                .await?
                .id,
        ),
        None => None,
    };
    Ok(Scope {
        only,
        company,
        group,
    })
}

/// The conditions of somebody's view.
async fn conditions(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    view: Option<Uuid>,
) -> ApiResult<Vec<(DeviceColumn, ColumnTest)>> {
    let Some(view) = view else {
        return Ok(Vec::new());
    };
    let view = db::device_views::get(conn, current.user().id, DeviceViewId::from_uuid(view))
        .await
        .map_err(crate::device_views::missing)?;
    let tests = view.table.conditions.iter();
    Ok(tests
        .map(|c| Ok((c.column, c.test()?)))
        .collect::<Result<_, model::ValidationError>>()?)
}

impl Rmm {
    fn presence(&self) -> Presence {
        let mut now = Presence::default();
        for (device, agent) in self.agents.online() {
            match agent {
                AgentKind::Rmm => now.online.push(device),
                AgentKind::Remote => now.remote.push(device),
            }
        }
        now.in_session = self.agents.in_session();
        now
    }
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
        (status = NOT_FOUND, description = "No such company, group or view",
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
    let only = current.companies();
    let search = searched(params.q);
    let found = searched(params.found);
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let scope = scoped(
        &mut conn,
        &current,
        only.as_deref(),
        params.company_id,
        params.group_id,
    )
    .await?;
    let conditions = conditions(&mut conn, &current, params.view).await?;
    let page = db::device_list::list(
        &mut conn,
        &ListQuery {
            scope,
            filter: Filter {
                conditions: &conditions,
                search: &search,
                found: params
                    .found_in
                    .filter(|_| !found.is_empty())
                    .map(|f| (f.into(), found.as_str())),
                in_company: params.in_company.map(CompanyId::from_uuid),
                site: params.site_id.map(SiteId::from_uuid),
                last_user: params.last_user.as_deref(),
                os: params.os.as_deref(),
                model: params.model.as_deref(),
            },
            sort: params.sort.unwrap_or_default(),
            descending: matches!(params.order, Some(DeviceSortOrder::Desc)),
            offset: i64::from(params.offset.unwrap_or(0)),
            limit: i64::from(limit),
        },
        &rmm.presence(),
    )
    .await?;
    let extras = if params.extras == Some(true) {
        let ids: Vec<DeviceId> = page.devices.iter().map(|d| d.id).collect();
        db::device_list::extras(&mut conn, &ids).await?
    } else {
        Vec::new()
    };
    Ok(axum::Json(DevicePage {
        items: page
            .devices
            .into_iter()
            .map(|d| DeviceView::new(d, &rmm.agents))
            .collect(),
        extras: extras
            .into_iter()
            .map(|e| DeviceExtra::new(e, &current))
            .collect(),
        matching: page.matching,
        total: page.total,
    }))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeviceSearchParams {
    /// What to look for; nothing is found for less than two characters.
    pub q: String,
    /// Only among this company's devices.
    pub company_id: Option<Uuid>,
    /// Only among the devices in this group.
    pub group_id: Option<Uuid>,
    /// Only among those that meet the conditions of this view of yours.
    pub view: Option<Uuid>,
}

/// Something a search could be for.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSuggestion {
    /// What was found. For the last user, operating system and model it is
    /// also what `listDevices` takes to show those devices.
    pub text: String,
    /// A site's company, a device's friendly name, or the name of the device
    /// that has the serial number or address.
    #[schema(required = true)]
    pub of: Option<String>,
    /// The company's or site's id.
    #[schema(required = true)]
    pub id: Option<Uuid>,
    /// The short id of the device this is about.
    #[schema(required = true)]
    pub device_short_id: Option<i64>,
    /// How many devices it is about, when it is not one.
    #[schema(required = true)]
    pub devices: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSuggestions {
    pub field: DeviceSearchField,
    /// Five at most; those that begin with the text come first.
    pub items: Vec<DeviceSuggestion>,
    /// How many there are.
    pub total: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSearchResult {
    /// The fields in which something was found.
    pub groups: Vec<DeviceSuggestions>,
}

/// Suggest what a text could mean among the devices you can access: a
/// company, a site, a user, a device, a serial number and so on.
#[utoipa::path(
    get,
    path = "/rmm/device-search",
    tag = "rmm",
    operation_id = "searchDevices",
    params(DeviceSearchParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "What was found", body = DeviceSearchResult),
        (status = NOT_FOUND, description = "No such company, group or view",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn search(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<DeviceSearchParams>,
) -> ApiResult<axum::Json<DeviceSearchResult>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let only = current.companies();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let scope = scoped(
        &mut conn,
        &current,
        only.as_deref(),
        params.company_id,
        params.group_id,
    )
    .await?;
    let text = searched(Some(params.q));
    let found = if text.chars().count() < SHORTEST_SEARCH {
        Vec::new()
    } else {
        let conditions = conditions(&mut conn, &current, params.view).await?;
        let now = rmm.presence();
        db::device_list::suggest(&mut conn, &scope, &conditions, &text, SUGGESTED, &now).await?
    };
    Ok(axum::Json(DeviceSearchResult {
        groups: found
            .into_iter()
            .map(|g| DeviceSuggestions {
                field: g.field.into(),
                items: g
                    .items
                    .into_iter()
                    .map(|i| DeviceSuggestion {
                        text: i.text,
                        of: i.of,
                        id: i.id,
                        device_short_id: i.short_id,
                        devices: i.devices,
                    })
                    .collect(),
                total: g.total,
            })
            .collect(),
    }))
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
    let detail = serde_json::json!({
        "name": device.facts.host_name,
        "friendly_name": device.friendly_name,
    });
    let entry = audit(&current, ip, "device.archive", &device, detail);
    let archived = rmm.archive(&mut tx, &device, None, &entry).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    let device = archived.device.clone();
    rmm.archived(archived).await?;
    Ok(axum::Json(DeviceView::new(device, &rmm.agents)))
}

/// A device that was archived, and what ended with it.
pub(crate) struct Archived {
    device: Device,
    closed: Vec<model::AlertId>,
    stopped: Vec<db::jobs::Changed>,
}

impl Rmm {
    /// Archives a device whose row is locked. After the commit goes
    /// [`archived`](Self::archived).
    pub(crate) async fn archive(
        &self,
        conn: &mut db::PgConnection,
        device: &Device,
        reason: Option<&str>,
        entry: &db::audit::Entry<'_>,
    ) -> Result<Archived, db::Error> {
        let id = device.id;
        db::devices::archive(&mut *conn, id, reason).await?;
        db::uninstalls::cancel(&mut *conn, &[id]).await?;
        let closed = db::alerts::close_archived(&mut *conn, id).await?;
        let why = "the device was archived";
        let stopped = db::jobs::cancel(&mut *conn, db::jobs::Stop::Device(id), None, why).await?;
        db::audit::record(&mut *conn, entry).await?;
        Ok(Archived {
            device: db::devices::get(&mut *conn, id).await?,
            closed,
            stopped,
        })
    }

    /// Ends all there is with the device, whose agents are refused now.
    pub(crate) async fn archived(&self, archived: Archived) -> Result<(), db::Error> {
        let Archived {
            device,
            closed,
            stopped,
        } = archived;
        self.stop_runs(device.id, stopped.iter().map(|c| c.run.run));
        self.runs_changed(&stopped);
        self.terminals
            .end_of_device(device.id, "the device was archived");
        self.agents.revoke(device.id);
        self.tell_of_alerts(&closed).await?;
        self.agents.publish(DeviceEvent {
            company_id: device.company_id,
            device_id: device.id,
            change: DeviceChange::Removed,
        });
        Ok(())
    }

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
