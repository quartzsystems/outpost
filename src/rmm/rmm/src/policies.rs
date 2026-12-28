// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies, and where they are assigned.

use std::net::IpAddr;

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use db::policies::{Affected, Assignment, Inherited, Target, Usage};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{
    AlertId, Check, CheckId, CheckKind, CompanyId, DeviceId, FreeSpace, OffsetDateTime, Policy,
    PolicyFeatures, PolicyId, PolicyInput, PolicySettings, SiteId, Volumes,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{authorize_in, no_such_device, view_enum},
};

view_enum!(
    /// How bad it is when a check fails.
    SeverityView from Severity { Warning, Critical }
);
view_enum!(
    /// Where a policy comes from: assigned here, or inherited.
    PolicySourceView from PolicySource { Device, Site, Company, Default }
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
            },
        }
    }
}

/// How many companies, sites and devices a policy is assigned to, of those
/// you can access.
#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyUsage {
    pub companies: i64,
    pub sites: i64,
    pub devices: i64,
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
    /// Applies to every device with no assignment nearer.
    pub is_default: bool,
    /// The one every instance has. It cannot be deleted.
    pub is_built_in: bool,
    pub monitoring: MonitoringView,
    pub remote_access: bool,
    pub patching: bool,
    /// Whether tasks run on its devices.
    pub scripts: bool,
    /// Whether terminals open on its devices.
    pub terminal: bool,
    pub usage: PolicyUsage,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl PolicyView {
    fn new(p: Policy, usage: Usage) -> Self {
        Self {
            id: p.id.as_uuid(),
            short_id: p.short_id,
            name: p.name,
            description: p.description,
            version: p.version,
            is_default: p.is_default,
            is_built_in: p.is_built_in,
            monitoring: MonitoringView {
                checks: p.settings.checks.into_iter().map(Into::into).collect(),
                email: p.settings.email,
            },
            remote_access: p.settings.remote_access,
            patching: p.settings.patching,
            scripts: p.settings.scripts,
            terminal: p.settings.terminal,
            usage: PolicyUsage {
                companies: usage.companies,
                sites: usage.sites,
                devices: usage.devices,
            },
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
#[serde(deny_unknown_fields)]
pub struct SavePolicy {
    pub name: String,
    pub description: String,
    pub monitoring: MonitoringView,
    pub remote_access: bool,
    pub patching: bool,
    /// Whether tasks run on its devices.
    pub scripts: bool,
    /// Whether terminals open on its devices.
    pub terminal: bool,
}

impl SavePolicy {
    fn validate(self) -> ApiResult<PolicyInput> {
        let checks = self.monitoring.checks.into_iter().map(Into::into).collect();
        let settings = PolicySettings::new(
            checks,
            self.monitoring.email,
            PolicyFeatures {
                remote_access: self.remote_access,
                patching: self.patching,
                scripts: self.scripts,
                terminal: self.terminal,
            },
        )?;
        Ok(PolicyInput::new(&self.name, &self.description, settings)?)
    }
}

fn no_such_policy() -> ApiError {
    ApiError::not_found("No such policy.")
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_policy(),
        db::Error::Conflict(_) => ApiError::conflict("name_taken", "Another policy has this name."),
        other => other.into(),
    }
}

async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<PolicyId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(PolicyId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_policy())?;
    db::policies::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

fn entry<'a>(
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

/// The policy with its use as the actor sees it.
async fn view(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: PolicyId,
) -> ApiResult<PolicyView> {
    let only = current.companies();
    db::policies::list(conn, only.as_deref())
        .await?
        .into_iter()
        .find(|(p, _)| p.id == id)
        .map(|(p, usage)| PolicyView::new(p, usage))
        .ok_or_else(no_such_policy)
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
    let only = current.companies();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let policies = db::policies::list(&mut conn, only.as_deref()).await?;
    Ok(axum::Json(PolicyList {
        items: policies
            .into_iter()
            .map(|(p, usage)| PolicyView::new(p, usage))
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
    Ok(axum::Json(view(&mut conn, &current, id).await?))
}

/// Create a policy. It applies nowhere until it is assigned.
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
    let detail = serde_json::json!({ "name": policy.name, "settings": policy.settings });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "policy.create", policy.id, detail),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    let view = PolicyView::new(policy, Usage::default());
    Ok((StatusCode::CREATED, axum::Json(view)).into_response())
}

/// Replace a policy's name, description and all three parts. Every device it
/// applies to gets the change within seconds.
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
        serde_json::json!(before.settings),
        serde_json::json!(input.settings),
    );
    if changes.is_empty() {
        return Ok(axum::Json(view(&mut tx, &current, id).await?));
    }
    db::policies::update(&mut tx, id, &input)
        .await
        .map_err(missing)?;
    let affected = db::policies::affected(&mut *tx, Affected::Policy(id)).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    changes.insert("policy".into(), input.name.into());
    let detail = serde_json::Value::Object(changes);
    db::audit::record(&mut *tx, &entry(&current, ip, "policy.update", id, detail)).await?;
    let view = view(&mut tx, &current, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

/// "1 site", "2 sites".
fn count(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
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
    let usage = db::policies::usage(&mut tx, id).await?;
    if !usage.is_none() {
        return Err(ApiError::conflict(
            "policy_in_use",
            format!(
                "This policy is used by {}, {} and {}.",
                count(usage.companies, "company", "companies"),
                count(usage.sites, "site", "sites"),
                count(usage.devices, "device", "devices"),
            ),
        ));
    }
    db::policies::archive(&mut tx, id).await?;
    let detail = serde_json::json!({ "name": policy.name });
    db::audit::record(&mut *tx, &entry(&current, ip, "policy.delete", id, detail)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Make a policy the instance's default: it applies wherever none is assigned.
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
    if policy.is_default {
        return Ok(axum::Json(view(&mut tx, &current, id).await?));
    }
    db::policies::set_default(&mut tx, id).await?;
    let affected = db::policies::affected(&mut *tx, Affected::Default).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    let detail = serde_json::json!({ "name": policy.name });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "policy.set_default", id, detail),
    )
    .await?;
    let view = view(&mut tx, &current, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

// Assignments.

/// What a policy is assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentTarget {
    Company,
    Site,
    Device,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AssignmentView {
    pub target: AssignmentTarget,
    /// Of the company, site or device.
    pub id: Uuid,
    pub name: String,
    pub company_id: Uuid,
    pub company_short_id: i64,
    pub company_name: String,
    /// Of the device, for one.
    #[schema(required = true)]
    pub device_short_id: Option<i64>,
}

impl From<Assignment> for AssignmentView {
    fn from(a: Assignment) -> Self {
        let (target, id) = match a.target {
            Target::Company(id) => (AssignmentTarget::Company, id.as_uuid()),
            Target::Site(id) => (AssignmentTarget::Site, id.as_uuid()),
            Target::Device(id) => (AssignmentTarget::Device, id.as_uuid()),
        };
        Self {
            target,
            id,
            name: a.name,
            company_id: a.company_id.as_uuid(),
            company_short_id: a.company_short_id,
            company_name: a.company_name,
            device_short_id: a.device_short_id,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AssignmentList {
    pub items: Vec<AssignmentView>,
}

/// Where a policy is assigned, in the companies you can access.
#[utoipa::path(
    get,
    path = "/rmm/policies/{id}/assignments",
    tag = "rmm",
    operation_id = "listPolicyAssignments",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "Companies, then sites, then devices", body = AssignmentList),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assignments(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<AssignmentList>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let only = current.companies();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    db::policies::get(&mut *conn, id).await.map_err(missing)?;
    let items = db::policies::assignments(&mut *conn, id, only.as_deref()).await?;
    Ok(axum::Json(AssignmentList {
        items: items.into_iter().map(Into::into).collect(),
    }))
}

/// Which policy applies to a company's devices, or a site's.
#[derive(Debug, Serialize, ToSchema)]
pub struct InheritedPolicyView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
    pub source: PolicySourceView,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SitePolicyView {
    pub site_id: Uuid,
    pub policy: InheritedPolicyView,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyPolicies {
    /// For the company's devices, where their site has none of its own.
    pub company: InheritedPolicyView,
    pub sites: Vec<SitePolicyView>,
}

fn no_such_company() -> ApiError {
    ApiError::not_found("No such company.")
}

fn no_such_site() -> ApiError {
    ApiError::not_found("No such site.")
}

/// The policies of a company and of each of its sites.
#[utoipa::path(
    get,
    path = "/rmm/companies/{id}/policies",
    tag = "rmm",
    operation_id = "getCompanyPolicies",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The policies", body = CompanyPolicies),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn of_company(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<CompanyPolicies>> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::DeviceRead, id, no_such_company)?;
    let mut company = None;
    let mut sites = Vec::new();
    for i in db::policies::of_company(&rmm.pool, id).await? {
        let Inherited {
            site,
            policy_id,
            policy_short_id,
            policy_name,
            source,
        } = i;
        let policy = InheritedPolicyView {
            id: policy_id.as_uuid(),
            short_id: policy_short_id,
            name: policy_name,
            source: source.into(),
        };
        match site {
            Some(site) => sites.push(SitePolicyView {
                site_id: site.as_uuid(),
                policy,
            }),
            None => company = Some(policy),
        }
    }
    let company = company.ok_or_else(|| ApiError::internal("there is no default policy"))?;
    Ok(axum::Json(CompanyPolicies { company, sites }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignPolicy {
    /// Null: none of its own, it inherits.
    #[schema(required = true)]
    pub policy_id: Option<Uuid>,
}

/// The most devices one request assigns a policy to.
const MAX_AT_ONCE: usize = 1000;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignPolicyToDevices {
    /// 1 to 1000 devices.
    pub device_ids: Vec<Uuid>,
    /// Null: none of their own, they inherit.
    #[schema(required = true)]
    pub policy_id: Option<Uuid>,
}

/// Assigns a policy and notes it in the audit log, if it is a change.
async fn assign(
    tx: &mut db::PgConnection,
    current: &CurrentSession,
    ip: Option<IpAddr>,
    target: Target,
    company: CompanyId,
    policy: Option<PolicyId>,
) -> ApiResult<bool> {
    let before = db::policies::assigned(&mut *tx, target).await?;
    if before.as_ref().map(|(id, _)| *id) == policy {
        return Ok(false);
    }
    db::policies::assign(&mut *tx, target, policy)
        .await
        .map_err(|e| match e {
            db::Error::Invalid(_) => ApiError::validation("policy_id: no such policy"),
            db::Error::Conflict(m) => ApiError::conflict("changed", m),
            other => other.into(),
        })?;
    let after = db::policies::assigned(&mut *tx, target).await?;
    let (resource_type, id) = match target {
        Target::Company(id) => ("company", id.as_uuid()),
        Target::Site(id) => ("site", id.as_uuid()),
        Target::Device(id) => ("device", id.as_uuid()),
    };
    db::audit::record(
        &mut *tx,
        &db::audit::Entry {
            actor_id: Some(current.user().id),
            company_id: Some(company),
            action: "policy.assign",
            resource_type,
            resource_id: Some(id),
            ip,
            detail: serde_json::json!({
                "from": before.map(|(_, name)| name),
                "to": after.map(|(_, name)| name),
            }),
        },
    )
    .await?;
    Ok(true)
}

impl Rmm {
    /// Finishes a transaction that assigned policies.
    async fn assigned(
        &self,
        mut tx: db::Transaction<'_, db::Postgres>,
        targets: &[Target],
    ) -> ApiResult<()> {
        let mut affected = Vec::new();
        for target in targets {
            affected.extend(db::policies::affected(&mut *tx, Affected::Target(*target)).await?);
        }
        let closed = db::alerts::close_removed(&mut tx).await?;
        tx.commit().await.map_err(ApiError::internal)?;
        self.policies_changed(&affected, &closed).await
    }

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

/// Assign a policy to a company, or have it inherit the default again.
#[utoipa::path(
    put,
    path = "/rmm/companies/{id}/policy",
    tag = "rmm",
    operation_id = "assignCompanyPolicy",
    params(("id" = Uuid, Path, description = "Company id")),
    request_body = AssignPolicy,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Assigned"),
        (status = FORBIDDEN, description = "Needs policies.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assign_company(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<AssignPolicy>,
) -> ApiResult<StatusCode> {
    let company = CompanyId::from_uuid(id);
    authorize_in(&current, Action::PolicyAssign, company, no_such_company)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    if !db::companies::is_active(&mut *tx, company).await? {
        return Err(no_such_company());
    }
    let target = Target::Company(company);
    let policy = body.policy_id.map(PolicyId::from_uuid);
    if assign(&mut tx, &current, ip, target, company, policy).await? {
        rmm.assigned(tx, &[target]).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Assign a policy to a site, or have it inherit its company's again.
#[utoipa::path(
    put,
    path = "/rmm/sites/{id}/policy",
    tag = "rmm",
    operation_id = "assignSitePolicy",
    params(("id" = Uuid, Path, description = "Site id")),
    request_body = AssignPolicy,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Assigned"),
        (status = FORBIDDEN, description = "Needs policies.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such site",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assign_site(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<AssignPolicy>,
) -> ApiResult<StatusCode> {
    let site = SiteId::from_uuid(id);
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let company = db::sites::company_of(&mut *tx, site)
        .await?
        .ok_or_else(no_such_site)?;
    authorize_in(&current, Action::PolicyAssign, company, no_such_site)?;
    let target = Target::Site(site);
    let policy = body.policy_id.map(PolicyId::from_uuid);
    if assign(&mut tx, &current, ip, target, company, policy).await? {
        rmm.assigned(tx, &[target]).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn assign_to_devices(
    rmm: &Rmm,
    current: &CurrentSession,
    ip: Option<IpAddr>,
    devices: &[DeviceId],
    policy: Option<PolicyId>,
) -> ApiResult<()> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let mut targets = Vec::new();
    for id in devices {
        let device = db::devices::get(&mut *tx, *id).await.map_err(|e| match e {
            db::Error::NotFound => no_such_device(),
            other => other.into(),
        })?;
        let company = device.company_id;
        authorize_in(current, Action::PolicyAssign, company, no_such_device)?;
        crate::devices::not_archived(&device)?;
        let target = Target::Device(*id);
        if assign(&mut tx, current, ip, target, company, policy).await? {
            targets.push(target);
        }
    }
    if !targets.is_empty() {
        rmm.assigned(tx, &targets).await?;
    }
    Ok(())
}

/// Assign a policy to a device, or have it inherit its site's again.
#[utoipa::path(
    put,
    path = "/rmm/devices/{id}/policy",
    tag = "rmm",
    operation_id = "assignDevicePolicy",
    params(("id" = Uuid, Path, description = "Device id")),
    request_body = AssignPolicy,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Assigned"),
        (status = FORBIDDEN, description = "Needs policies.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The device is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assign_device(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<AssignPolicy>,
) -> ApiResult<StatusCode> {
    let policy = body.policy_id.map(PolicyId::from_uuid);
    assign_to_devices(&rmm, &current, ip, &[DeviceId::from_uuid(id)], policy).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Assign a policy to many devices at once, or have them inherit again: all
/// of them, or none if one is refused.
#[utoipa::path(
    post,
    path = "/rmm/devices/policy",
    tag = "rmm",
    operation_id = "assignDevicesPolicy",
    request_body = AssignPolicyToDevices,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Assigned"),
        (status = FORBIDDEN, description = "Needs policies.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "A device is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input, or no such policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assign_devices(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<AssignPolicyToDevices>,
) -> ApiResult<StatusCode> {
    let mut devices: Vec<DeviceId> = body
        .device_ids
        .into_iter()
        .map(DeviceId::from_uuid)
        .collect();
    devices.sort_unstable();
    devices.dedup();
    if devices.is_empty() || devices.len() > MAX_AT_ONCE {
        return Err(ApiError::validation(format!(
            "device_ids: must be 1 to {MAX_AT_ONCE}"
        )));
    }
    let policy = body.policy_id.map(PolicyId::from_uuid);
    assign_to_devices(&rmm, &current, ip, &devices, policy).await?;
    Ok(StatusCode::NO_CONTENT)
}
