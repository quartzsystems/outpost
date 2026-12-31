// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies. Packages bring them to devices.

use std::net::IpAddr;

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use db::policies::Affected;
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{
    AlertId, Check, CheckId, CheckKind, CommunicatorSettings, DeviceId, FreeSpace, Named,
    OffsetDateTime, PackageId, Policy, PolicyContent, PolicyFeatures, PolicyId, PolicyInput,
    PolicySettings, SessionSettings, TraySettings, Volumes,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{Rmm, devices::view_enum};

view_enum!(
    /// How bad it is when a check fails.
    SeverityView from Severity { Warning, Critical }
);
view_enum!(
    /// The devices an Offline check is for.
    CheckedDevicesView from CheckedDevices { All, Desktops, Servers }
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FreeSpaceUnit {
    Percent,
    /// 2^30 bytes.
    Gigabytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VolumeScope {
    All,
    /// The one the system starts from.
    System,
    /// Those in `names`.
    Named,
}

/// What is checked.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckKindView {
    /// Fails when the average stays above `percent` for `minutes`.
    Cpu { percent: u32, minutes: u32 },
    /// Fails when more than `percent` is used for `minutes`.
    Memory { percent: u32, minutes: u32 },
    /// Fails when a volume has less than this free.
    Disk {
        free: u32,
        unit: FreeSpaceUnit,
        volumes: VolumeScope,
        /// Mount points or drive letters, for `named`; otherwise empty.
        #[serde(default)]
        names: Vec<String>,
    },
    /// Fails when a service is not running for 2 minutes. Not checked on a
    /// system it has no name for.
    Service {
        #[schema(required = true)]
        windows: Option<String>,
        #[schema(required = true)]
        linux: Option<String>,
    },
    /// Fails when the device has not been connected for `minutes`.
    Offline {
        minutes: u32,
        devices: CheckedDevicesView,
    },
    /// Fails when an update has been missing for `days`.
    UpdatesMissing { days: u32 },
    /// Fails when a restart has been pending for `days`.
    RestartPending { days: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CheckView {
    /// Any new one for a new check; keep it when changing the check, and its
    /// open alerts stay open.
    pub id: Uuid,
    pub name: String,
    pub severity: SeverityView,
    pub enabled: bool,
    #[serde(flatten)]
    pub check: CheckKindView,
}

/// What a policy checks on a device.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MonitoringView {
    pub checks: Vec<CheckView>,
    /// Alerts of these checks may send e-mail, as the alert settings say.
    pub email: bool,
}

impl From<Check> for CheckView {
    fn from(c: Check) -> Self {
        Self {
            id: c.id.as_uuid(),
            name: c.name,
            severity: c.severity.into(),
            enabled: c.enabled,
            check: match c.kind {
                CheckKind::Cpu { percent, minutes } => CheckKindView::Cpu { percent, minutes },
                CheckKind::Memory { percent, minutes } => {
                    CheckKindView::Memory { percent, minutes }
                }
                CheckKind::Disk { free, volumes } => {
                    let (unit, free) = match free {
                        FreeSpace::Percent(n) => (FreeSpaceUnit::Percent, n),
                        FreeSpace::Gigabytes(n) => (FreeSpaceUnit::Gigabytes, n),
                    };
                    let (volumes, names) = match volumes {
                        Volumes::All => (VolumeScope::All, Vec::new()),
                        Volumes::System => (VolumeScope::System, Vec::new()),
                        Volumes::Named(names) => (VolumeScope::Named, names),
                    };
                    CheckKindView::Disk {
                        free,
                        unit,
                        volumes,
                        names,
                    }
                }
                CheckKind::Service { windows, linux } => CheckKindView::Service { windows, linux },
                CheckKind::Offline { minutes, devices } => CheckKindView::Offline {
                    minutes,
                    devices: devices.into(),
                },
                CheckKind::UpdatesMissing { days } => CheckKindView::UpdatesMissing { days },
                CheckKind::RestartPending { days } => CheckKindView::RestartPending { days },
            },
        }
    }
}

impl From<CheckView> for Check {
    fn from(c: CheckView) -> Self {
        Self {
            id: CheckId::from_uuid(c.id),
            name: c.name,
            severity: c.severity.into(),
            enabled: c.enabled,
            kind: match c.check {
                CheckKindView::Cpu { percent, minutes } => CheckKind::Cpu { percent, minutes },
                CheckKindView::Memory { percent, minutes } => {
                    CheckKind::Memory { percent, minutes }
                }
                CheckKindView::Disk {
                    free,
                    unit,
                    volumes,
                    names,
                } => CheckKind::Disk {
                    free: match unit {
                        FreeSpaceUnit::Percent => FreeSpace::Percent(free),
                        FreeSpaceUnit::Gigabytes => FreeSpace::Gigabytes(free),
                    },
                    volumes: match volumes {
                        VolumeScope::All => Volumes::All,
                        VolumeScope::System => Volumes::System,
                        VolumeScope::Named => Volumes::Named(names),
                    },
                },
                CheckKindView::Service { windows, linux } => CheckKind::Service { windows, linux },
                CheckKindView::Offline { minutes, devices } => CheckKind::Offline {
                    minutes,
                    devices: devices.into(),
                },
                CheckKindView::UpdatesMissing { days } => CheckKind::UpdatesMissing { days },
                CheckKindView::RestartPending { days } => CheckKind::RestartPending { days },
            },
        }
    }
}

/// A policy or a package, to name it and link to it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NamedView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

impl From<Named<PolicyId>> for NamedView {
    fn from(n: Named<PolicyId>) -> Self {
        Self {
            id: n.id.as_uuid(),
            short_id: n.short_id,
            name: n.name,
        }
    }
}

impl From<Named<PackageId>> for NamedView {
    fn from(n: Named<PackageId>) -> Self {
        Self {
            id: n.id.as_uuid(),
            short_id: n.short_id,
            name: n.name,
        }
    }
}

/// What a policy says, by its kind.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PolicyContentView {
    /// Checks and features, for every device.
    Endpoint {
        monitoring: MonitoringView,
        remote_access: bool,
        /// Whether tasks run on its devices.
        scripts: bool,
        /// Whether terminals open on its devices.
        terminal: bool,
    },
    /// Updates, for devices whose type is Desktop.
    DesktopUpdates { updates: patching::Settings },
    /// Updates, for devices whose type is Server.
    ServerUpdates { updates: patching::Settings },
    /// What the person at a device sees of Outpost, for every device.
    Communicator {
        tray: TraySettings,
        sessions: SessionSettings,
    },
}

impl From<PolicyContent> for PolicyContentView {
    fn from(c: PolicyContent) -> Self {
        match c {
            PolicyContent::Endpoint(s) => Self::Endpoint {
                remote_access: s.remote_access,
                scripts: s.scripts,
                terminal: s.terminal,
                monitoring: MonitoringView {
                    checks: s.checks.into_iter().map(Into::into).collect(),
                    email: s.email,
                },
            },
            PolicyContent::DesktopUpdates(updates) => Self::DesktopUpdates { updates },
            PolicyContent::ServerUpdates(updates) => Self::ServerUpdates { updates },
            PolicyContent::Communicator(s) => Self::Communicator {
                tray: s.tray,
                sessions: s.sessions,
            },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/policies/123456789`.
    pub short_id: i64,
    pub name: String,
    pub description: String,
    /// Another after every change.
    pub version: i64,
    /// The Endpoint policy of packages that name none.
    pub is_default: bool,
    /// The one every instance has. It cannot be deleted.
    pub is_built_in: bool,
    #[serde(flatten)]
    pub content: PolicyContentView,
    /// The icon a Communicator policy has of its own, a PNG; null for
    /// Outpost's, and for policies of other kinds.
    #[schema(required = true)]
    pub icon_url: Option<String>,
    /// The packages that hold it.
    pub packages: Vec<NamedView>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl PolicyView {
    fn new(p: Policy, packages: Vec<Named<PackageId>>, icon: Option<OffsetDateTime>) -> Self {
        Self {
            id: p.id.as_uuid(),
            short_id: p.short_id,
            name: p.name,
            description: p.description,
            version: p.version,
            is_default: p.is_default,
            is_built_in: p.is_built_in,
            content: p.content.into(),
            icon_url: icon.map(|at| icon_url(p.id, at)),
            packages: packages.into_iter().map(Into::into).collect(),
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyList {
    pub items: Vec<PolicyView>,
}

/// A policy as it should be.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SavePolicy {
    pub name: String,
    pub description: String,
    /// The kind of a policy never changes.
    #[serde(flatten)]
    pub content: PolicyContentView,
}

impl SavePolicy {
    fn validate(self) -> ApiResult<PolicyInput> {
        let checked = |s: patching::Settings| s.check().map_err(model::ValidationError::from);
        let content = match self.content {
            PolicyContentView::Endpoint {
                monitoring,
                remote_access,
                scripts,
                terminal,
            } => PolicyContent::Endpoint(PolicySettings::new(
                monitoring.checks.into_iter().map(Into::into).collect(),
                monitoring.email,
                PolicyFeatures {
                    remote_access,
                    scripts,
                    terminal,
                },
            )?),
            PolicyContentView::DesktopUpdates { updates } => {
                PolicyContent::DesktopUpdates(checked(updates)?)
            }
            PolicyContentView::ServerUpdates { updates } => {
                PolicyContent::ServerUpdates(checked(updates)?)
            }
            PolicyContentView::Communicator { tray, sessions } => {
                PolicyContent::Communicator(CommunicatorSettings::new(tray, sessions)?)
            }
        };
        Ok(PolicyInput::new(&self.name, &self.description, content)?)
    }
}

/// The address of a policy's own icon as of `at`.
fn icon_url(id: PolicyId, at: OffsetDateTime) -> String {
    let v = at.unix_timestamp_nanos() / 1_000_000;
    format!("/api/v1/rmm/policies/{id}/icon?v={v}")
}

fn no_such_policy() -> ApiError {
    ApiError::not_found("No such policy.")
}

pub(crate) fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_policy(),
        db::Error::Conflict(_) => ApiError::conflict("name_taken", "Another policy has this name."),
        other => other.into(),
    }
}

pub(crate) async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<PolicyId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(PolicyId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_policy())?;
    db::policies::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

fn document(content: &PolicyContent) -> ApiResult<serde_json::Value> {
    content.to_json().map_err(ApiError::internal)
}

pub(crate) fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    policy: PolicyId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "policy",
        resource_id: Some(policy.as_uuid()),
        ip,
        detail,
    }
}

pub(crate) async fn view(conn: &mut db::PgConnection, id: PolicyId) -> ApiResult<PolicyView> {
    let policy = db::policies::get(&mut *conn, id).await.map_err(missing)?;
    let mut packages = db::policies::packages(&mut *conn, Some(id)).await?;
    let icons = db::communicators::icon_times(conn).await?;
    Ok(PolicyView::new(
        policy,
        packages.remove(&id).unwrap_or_default(),
        icons.get(&id).copied(),
    ))
}

/// List the instance's policies by name.
#[utoipa::path(
    get,
    path = "/rmm/policies",
    tag = "rmm",
    operation_id = "listPolicies",
    security(("session" = [])),
    responses(
        (status = OK, description = "The policies", body = PolicyList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<PolicyList>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let policies = db::policies::list(&rmm.pool).await?;
    let mut packages = db::policies::packages(&rmm.pool, None).await?;
    let icons = db::communicators::icon_times(&rmm.pool).await?;
    Ok(axum::Json(PolicyList {
        items: policies
            .into_iter()
            .map(|p| {
                let packages = packages.remove(&p.id).unwrap_or_default();
                let icon = icons.get(&p.id).copied();
                PolicyView::new(p, packages, icon)
            })
            .collect(),
    }))
}

/// Get one policy, by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/policies/{id}",
    tag = "rmm",
    operation_id = "getPolicy",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The policy", body = PolicyView),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<PolicyView>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    Ok(axum::Json(view(&mut conn, id).await?))
}

/// Create a policy. It applies nowhere until a package holds it.
#[utoipa::path(
    post,
    path = "/rmm/policies",
    tag = "rmm",
    operation_id = "createPolicy",
    request_body = SavePolicy,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new policy", body = PolicyView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Another policy has this name (`name_taken`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SavePolicy>,
) -> ApiResult<Response> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let policy = db::policies::create(&mut tx, &input)
        .await
        .map_err(missing)?;
    let detail = serde_json::json!({
        "name": policy.name,
        "kind": policy.content.kind().as_str(),
        "settings": document(&policy.content)?,
    });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "policy.create", policy.id, detail),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    let view = PolicyView::new(policy, Vec::new(), None);
    Ok((StatusCode::CREATED, axum::Json(view)).into_response())
}

/// Replace a policy's name, description and settings. Every device it applies
/// to gets the change within seconds.
#[utoipa::path(
    put,
    path = "/rmm/policies/{id}",
    tag = "rmm",
    operation_id = "updatePolicy",
    params(("id" = String, Path, description = "Policy id or short id")),
    request_body = SavePolicy,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The policy as saved", body = PolicyView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Another policy has this name (`name_taken`)",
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
    Json(body): Json<SavePolicy>,
) -> ApiResult<axum::Json<PolicyView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let before = db::policies::get_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    if before.content.kind() != input.content.kind() {
        return Err(ApiError::validation("kind: a policy keeps its kind"));
    }
    let mut changes = serde_json::Map::new();
    let mut note = |what: &str, from: serde_json::Value, to: serde_json::Value| {
        if from != to {
            changes.insert(what.into(), serde_json::json!({ "from": from, "to": to }));
        }
    };
    note("name", before.name.into(), input.name.clone().into());
    note(
        "description",
        before.description.into(),
        input.description.clone().into(),
    );
    note(
        "settings",
        document(&before.content)?,
        document(&input.content)?,
    );
    if changes.is_empty() {
        return Ok(axum::Json(view(&mut tx, id).await?));
    }
    db::policies::update(&mut tx, id, &input)
        .await
        .map_err(missing)?;
    let affected = db::policies::affected(&mut *tx, Affected::Policy(id)).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    changes.insert("policy".into(), input.name.into());
    let detail = serde_json::Value::Object(changes);
    db::audit::record(&mut *tx, &entry(&current, ip, "policy.update", id, detail)).await?;
    let view = view(&mut tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

/// "Desktops, Servers and 3 more".
pub(crate) fn some_of(names: &[String]) -> String {
    const SHOWN: usize = 5;
    let shown = names[..names.len().min(SHOWN)].join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Delete a policy that is not in use.
#[utoipa::path(
    delete,
    path = "/rmm/policies/{id}",
    tag = "rmm",
    operation_id = "deletePolicy",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "It is the built-in policy (`policy_built_in`), the \
            default (`policy_is_default`) or in use (`policy_in_use`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let policy = db::policies::get_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    if policy.is_built_in {
        return Err(ApiError::conflict(
            "policy_built_in",
            "The built-in policy cannot be deleted.",
        ));
    }
    if policy.is_default {
        return Err(ApiError::conflict(
            "policy_is_default",
            "This is the default policy. Choose another default first.",
        ));
    }
    if let Some(held) = db::policies::packages(&mut *tx, Some(id))
        .await?
        .remove(&id)
    {
        let names: Vec<_> = held.into_iter().map(|p| p.name).collect();
        return Err(ApiError::conflict(
            "policy_in_use",
            format!("This policy is in use in packages: {}.", some_of(&names)),
        ));
    }
    db::policies::archive(&mut *tx, id).await?;
    let detail = serde_json::json!({ "name": policy.name });
    db::audit::record(&mut *tx, &entry(&current, ip, "policy.delete", id, detail)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Make an Endpoint policy the instance's default: it applies wherever a
/// package names none.
#[utoipa::path(
    post,
    path = "/rmm/policies/{id}/default",
    tag = "rmm",
    operation_id = "setDefaultPolicy",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The policy", body = PolicyView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "It is not an Endpoint policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn set_default(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<PolicyView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let policy = db::policies::get_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    if policy.content.endpoint().is_none() {
        return Err(ApiError::validation(
            "id: only an Endpoint policy can be the default",
        ));
    }
    if policy.is_default {
        return Ok(axum::Json(view(&mut tx, id).await?));
    }
    db::policies::set_default(&mut tx, id).await?;
    let affected = db::policies::affected(&mut *tx, Affected::DefaultPolicy).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    let detail = serde_json::json!({ "name": policy.name });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "policy.set_default", id, detail),
    )
    .await?;
    let view = view(&mut tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

impl Rmm {
    /// Sends these devices the policy they have now, and tells whoever is
    /// watching, also of the alerts that closed for it. Call it once the
    /// change is committed.
    pub(crate) async fn policies_changed(
        &self,
        devices: &[DeviceId],
        closed: &[AlertId],
    ) -> ApiResult<()> {
        self.agents.send_policies(devices).await?;
        self.tell_of_alerts(closed).await?;
        self.devices_changed(devices).await?;
        Ok(())
    }
}
