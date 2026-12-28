// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Groups of devices: keeping them, and keeping who is in them current.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use db::device_groups::{Change, Named, UserKind};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{
    CompanyId, Condition, DeviceGroup, DeviceGroupId, DeviceGroupInput, DeviceId, GroupScope,
    OffsetDateTime, Rules, SiteId,
};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{DeviceView, authorize_in, no_such_device, readable},
    events::Event,
    jobs::StartedBy,
    policies::some_of,
};

/// How often changed devices are looked for.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Some rules look at the date.
const ALL_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Notes of changed devices taken at once.
const AT_ONCE: i64 = 2000;
/// Matching devices a preview names.
const SHOWN: i64 = 20;
/// The most devices one request adds or removes.
const MAX_DEVICES: usize = 10_000;

/// Which devices a group can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceGroupScope {
    /// Any device. Changing such a group needs access to all companies.
    All,
    Company {
        company_id: Uuid,
    },
    Site {
        site_id: Uuid,
    },
}

impl From<GroupScope> for DeviceGroupScope {
    fn from(s: GroupScope) -> Self {
        match s {
            GroupScope::All => Self::All,
            GroupScope::Company(id) => Self::Company {
                company_id: id.as_uuid(),
            },
            GroupScope::Site(id) => Self::Site {
                site_id: id.as_uuid(),
            },
        }
    }
}

impl From<DeviceGroupScope> for GroupScope {
    fn from(s: DeviceGroupScope) -> Self {
        match s {
            DeviceGroupScope::All => Self::All,
            DeviceGroupScope::Company { company_id } => {
                Self::Company(CompanyId::from_uuid(company_id))
            }
            DeviceGroupScope::Site { site_id } => Self::Site(SiteId::from_uuid(site_id)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceGroupKind {
    /// Holds the devices people put in it.
    Static,
    /// Holds every device that matches its rules.
    Dynamic,
}

/// A saved set of devices.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceGroupView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/groups/123456789`.
    pub short_id: i64,
    pub name: String,
    pub description: String,
    pub kind: DeviceGroupKind,
    pub scope: DeviceGroupScope,
    /// The company of the scope, also for a site.
    #[schema(required = true)]
    pub company_id: Option<Uuid>,
    #[schema(required = true)]
    pub company_name: Option<String>,
    #[schema(required = true)]
    pub site_name: Option<String>,
    /// How many devices are in it, of those you can access.
    pub devices: i64,
    pub created_by: StartedBy,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl DeviceGroupView {
    fn new(g: DeviceGroup, devices: i64) -> Self {
        Self {
            id: g.id.as_uuid(),
            short_id: g.short_id,
            name: g.name,
            description: g.description,
            kind: if g.rules.is_some() {
                DeviceGroupKind::Dynamic
            } else {
                DeviceGroupKind::Static
            },
            scope: g.scope.into(),
            company_id: g.company_id.map(|c| c.as_uuid()),
            company_name: g.company_name,
            site_name: g.site_name,
            devices,
            created_by: StartedBy {
                id: g.created_by.as_uuid(),
                name: g.created_by_name,
            },
            created_at: g.created_at,
            updated_at: g.updated_at,
        }
    }
}

/// The name of something a rule names.
#[derive(Debug, Serialize, ToSchema)]
pub struct RuleName {
    pub id: Uuid,
    pub name: String,
}

/// A group with its rules.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceGroupDetail {
    #[serde(flatten)]
    pub group: DeviceGroupView,
    /// Null for a static group.
    #[schema(required = true)]
    pub rules: Option<Rules>,
    /// What the rules name, as far as it still exists and you can access it.
    pub names: Vec<RuleName>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceGroupList {
    pub items: Vec<DeviceGroupView>,
}

/// A group as it should be.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveDeviceGroup {
    pub name: String,
    pub description: String,
    pub scope: DeviceGroupScope,
    /// Null for a static group. A group stays of the kind it was created as.
    #[schema(required = true)]
    pub rules: Option<Rules>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewDeviceGroup {
    pub scope: DeviceGroupScope,
    pub rules: Rules,
}

/// What rules match now, of the devices you can access.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceGroupPreview {
    pub matching: i64,
    /// The first 20 by name.
    pub items: Vec<DeviceView>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDevices {
    pub device_ids: Vec<Uuid>,
}

impl GroupDevices {
    fn validate(self) -> ApiResult<Vec<DeviceId>> {
        let mut ids = self.device_ids;
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() || ids.len() > MAX_DEVICES {
            return Err(ApiError::validation(format!(
                "device_ids: must be 1 to {MAX_DEVICES}"
            )));
        }
        Ok(ids.into_iter().map(DeviceId::from_uuid).collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupUserKind {
    ScheduledTask,
    /// Another group, whose rules name this one.
    Group,
    /// An exclusion of updates.
    Exclusion,
}

/// Something that uses a group.
#[derive(Debug, Serialize, ToSchema)]
pub struct GroupUser {
    pub kind: GroupUserKind,
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GroupUserList {
    pub items: Vec<GroupUser>,
}

fn no_such_group() -> ApiError {
    ApiError::not_found("No such group.")
}

fn refused(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_group(),
        db::Error::Invalid(what) => ApiError::validation(what),
        other => other.into(),
    }
}

/// What a group's scope is to `authorize`.
fn place(company: Option<CompanyId>) -> Resource {
    company.map_or(Resource::Instance, Resource::Company)
}

/// A group the actor may see, by id or short id, locked.
pub(crate) async fn visible(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<DeviceGroup> {
    let id = match id.parse::<Uuid>() {
        Ok(uuid) => DeviceGroupId::from_uuid(uuid),
        Err(_) => {
            let short_id = id.parse::<i64>().map_err(|_| no_such_group())?;
            db::device_groups::id_for_short_id(&mut *conn, short_id)
                .await
                .map_err(refused)?
        }
    };
    let group = db::device_groups::get(conn, id).await.map_err(refused)?;
    current
        .authorize(Action::DeviceGroupRead, place(group.company_id))
        .map_err(|_| no_such_group())?;
    Ok(group)
}

/// A group the actor may change, once nobody else is changing any.
async fn changeable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<DeviceGroup> {
    db::device_groups::lock(conn).await?;
    let group = visible(conn, current, id).await?;
    current.authorize(Action::DeviceGroupManage, place(group.company_id))?;
    Ok(group)
}

/// Checks that the actor may use this scope.
async fn authorize_scope(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    action: Action,
    scope: GroupScope,
) -> ApiResult<()> {
    match scope {
        GroupScope::All => current.authorize(action, Resource::Instance),
        GroupScope::Company(id) => {
            let missing = || ApiError::not_found("No such company.");
            let company = db::companies::get(conn, id).await.map_err(|_| missing())?;
            if company.archived_at.is_some() {
                return Err(missing());
            }
            authorize_in(current, action, id, missing)
        }
        GroupScope::Site(id) => {
            let missing = || ApiError::not_found("No such site.");
            let site = db::packages::sites(conn, None, current.companies().as_deref())
                .await?
                .into_iter()
                .find(|s| s.site_id == id)
                .ok_or_else(missing)?;
            authorize_in(current, action, site.company_id, missing)
        }
    }
}

/// What rules name, of what the actor can access.
async fn names(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    rules: &Rules,
) -> ApiResult<HashMap<(Named, Uuid), String>> {
    Ok(db::device_groups::named(conn, rules)
        .await?
        .into_iter()
        .filter(|(_, (_, company))| {
            company.is_none_or(|c| {
                current
                    .authorize(Action::CompanyRead, Resource::Company(c))
                    .is_ok()
            })
        })
        .map(|(key, (name, _))| (key, name))
        .collect())
}

/// Refuses rules that name what is not there, as far as the actor can tell.
async fn check_names(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    rules: &Rules,
) -> ApiResult<()> {
    let names = names(conn, current, rules).await?;
    for c in rules.conditions() {
        let (kind, id, what) = match c {
            Condition::Company { id, .. } => (Named::Company, id, "company"),
            Condition::Site { id, .. } => (Named::Site, id, "site"),
            Condition::UpdatePolicy { id, .. } => (Named::UpdatePolicy, id, "update policy"),
            Condition::Package { id, .. } => (Named::Package, id, "package"),
            Condition::Group { id, .. } => (Named::Group, id, "group"),
            _ => continue,
        };
        if !names.contains_key(&(kind, *id)) {
            return Err(ApiError::validation(format!(
                "rules: a condition names a {what} that does not exist"
            )));
        }
    }
    Ok(())
}

fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    group: &DeviceGroup,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: group.company_id,
        action,
        resource_type: "device_group",
        resource_id: Some(group.id.as_uuid()),
        ip,
        detail,
    }
}

/// What a group says, for the audit log.
fn describe(g: &DeviceGroup) -> serde_json::Value {
    serde_json::json!({
        "name": g.name,
        "description": g.description,
        "scope": DeviceGroupScope::from(g.scope),
        "rules": g.rules,
    })
}

async fn view(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    group: DeviceGroup,
) -> ApiResult<DeviceGroupDetail> {
    let counts = db::device_groups::counts(&mut *conn, current.companies().as_deref()).await?;
    let mut named = Vec::new();
    if let Some(rules) = &group.rules {
        named.extend(
            names(conn, current, rules)
                .await?
                .into_iter()
                .map(|((_, id), name)| RuleName { id, name }),
        );
        named.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
    }
    let rules = group.rules.clone();
    let devices = counts.get(&group.id).copied().unwrap_or_default();
    Ok(DeviceGroupDetail {
        group: DeviceGroupView::new(group, devices),
        rules,
        names: named,
    })
}

/// List the groups of devices whose scope you can access, by name.
#[utoipa::path(
    get,
    path = "/rmm/groups",
    tag = "rmm",
    operation_id = "listDeviceGroups",
    security(("session" = [])),
    responses(
        (status = OK, description = "The groups", body = DeviceGroupList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<DeviceGroupList>> {
    current.authorize(Action::DeviceGroupList, Resource::Instance)?;
    let only = current.companies();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let counts = db::device_groups::counts(&mut *conn, only.as_deref()).await?;
    let items = db::device_groups::list(&mut *conn, only.as_deref())
        .await?
        .into_iter()
        .map(|g| {
            let devices = counts.get(&g.id).copied().unwrap_or_default();
            DeviceGroupView::new(g, devices)
        })
        .collect();
    Ok(axum::Json(DeviceGroupList { items }))
}

/// Get one group, by id or short id. Its devices are those `listDevices`
/// gives for it.
#[utoipa::path(
    get,
    path = "/rmm/groups/{id}",
    tag = "rmm",
    operation_id = "getDeviceGroup",
    params(("id" = String, Path, description = "Group id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The group", body = DeviceGroupDetail),
        (status = NOT_FOUND, description = "No such group",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceGroupDetail>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let group = visible(&mut conn, &current, &id).await?;
    Ok(axum::Json(view(&mut conn, &current, group).await?))
}

/// Create a group: static, or dynamic with rules.
#[utoipa::path(
    post,
    path = "/rmm/groups",
    tag = "rmm",
    operation_id = "createDeviceGroup",
    request_body = SaveDeviceGroup,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new group", body = DeviceGroupDetail),
        (status = FORBIDDEN, description = "Needs device_groups.manage, and for all companies \
            access to them",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or site",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SaveDeviceGroup>,
) -> ApiResult<Response> {
    let scope = body.scope.into();
    let input = DeviceGroupInput::new(&body.name, &body.description, scope, body.rules)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    db::device_groups::lock(&mut tx).await?;
    authorize_scope(&mut tx, &current, Action::DeviceGroupManage, scope).await?;
    if let Some(rules) = &input.rules {
        check_names(&mut tx, &current, rules).await?;
    }
    let id = DeviceGroupId::new();
    let (group, changes) = db::device_groups::save(&mut tx, id, &input, current.user().id).await?;
    let detail = describe(&group);
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "device_group.create", &group, detail),
    )
    .await?;
    let view = view(&mut tx, &current, group).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.groups_changed(changes);
    Ok((StatusCode::CREATED, axum::Json(view)).into_response())
}

/// Replace a group's name, description, scope and rules. Who is in it follows
/// at once.
#[utoipa::path(
    put,
    path = "/rmm/groups/{id}",
    tag = "rmm",
    operation_id = "updateDeviceGroup",
    params(("id" = String, Path, description = "Group id or short id")),
    request_body = SaveDeviceGroup,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The group as saved", body = DeviceGroupDetail),
        (status = FORBIDDEN, description = "Needs device_groups.manage, and for all companies \
            access to them",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such group, company or site",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input, or rules that lead back to \
            the group",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<SaveDeviceGroup>,
) -> ApiResult<axum::Json<DeviceGroupDetail>> {
    let scope = body.scope.into();
    let input = DeviceGroupInput::new(&body.name, &body.description, scope, body.rules)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let before = changeable(&mut tx, &current, &id).await?;
    authorize_scope(&mut tx, &current, Action::DeviceGroupManage, scope).await?;
    if input.rules.is_some() != before.rules.is_some() {
        return Err(ApiError::validation(if before.rules.is_some() {
            "rules: a dynamic group needs rules"
        } else {
            "rules: a static group has none"
        }));
    }
    if let Some(rules) = &input.rules {
        check_names(&mut tx, &current, rules).await?;
        if db::device_groups::leads_back(&mut tx, before.id, rules).await? {
            return Err(ApiError::validation(
                "rules: a condition names a group that leads back to this one",
            ));
        }
    }
    let (after, changes) =
        db::device_groups::save(&mut tx, before.id, &input, current.user().id).await?;
    if db::device_groups::exclusions_go_round(&mut tx).await? {
        return Err(ApiError::validation(
            "rules: an exclusion is assigned to this group, or to one that names it, so its rules \
             cannot look at Update Compliance: the exclusion changes that",
        ));
    }
    let (from, to) = (describe(&before), describe(&after));
    if from != to {
        let detail = serde_json::json!({ "group": after.name, "from": from, "to": to });
        db::audit::record(
            &mut *tx,
            &entry(&current, ip, "device_group.update", &after, detail),
        )
        .await?;
    }
    let view = view(&mut tx, &current, after).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.groups_changed(changes);
    Ok(axum::Json(view))
}

/// Delete a group nothing uses.
#[utoipa::path(
    delete,
    path = "/rmm/groups/{id}",
    tag = "rmm",
    operation_id = "deleteDeviceGroup",
    params(("id" = String, Path, description = "Group id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs device_groups.manage, and for a group of all \
            companies access to them",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such group",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Something uses it (`group_in_use`)",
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
    let group = changeable(&mut tx, &current, &id).await?;
    let uses: Vec<String> = db::device_groups::uses(&mut tx, group.id)
        .await?
        .into_iter()
        .map(|u| match u.kind {
            UserKind::ScheduledTask => format!("the scheduled task {}", u.name),
            UserKind::Group => format!("the group {}", u.name),
            UserKind::Exclusion => format!("the exclusion {}", u.name),
        })
        .collect();
    if !uses.is_empty() {
        return Err(ApiError::conflict(
            "group_in_use",
            format!("{} is in use by {}.", group.name, some_of(&uses)),
        ));
    }
    db::device_groups::archive(&mut tx, group.id).await?;
    let detail = serde_json::json!({ "name": group.name });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "device_group.delete", &group, detail),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Count and name the devices rules match now, without saving anything.
#[utoipa::path(
    post,
    path = "/rmm/groups/preview",
    tag = "rmm",
    operation_id = "previewDeviceGroup",
    request_body = PreviewDeviceGroup,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "What they match", body = DeviceGroupPreview),
        (status = NOT_FOUND, description = "No such company or site",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid rules",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn preview(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Json(body): Json<PreviewDeviceGroup>,
) -> ApiResult<axum::Json<DeviceGroupPreview>> {
    let scope = body.scope.into();
    let rules = body.rules.check()?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    authorize_scope(&mut conn, &current, Action::DeviceGroupRead, scope).await?;
    check_names(&mut conn, &current, &rules).await?;
    let only = current.companies();
    let (matching, ids) =
        db::device_groups::preview(&mut conn, scope, &rules, only.as_deref(), SHOWN).await?;
    let mut devices: HashMap<DeviceId, _> = db::devices::get_many(&mut *conn, &ids)
        .await?
        .into_iter()
        .map(|d| (d.id, d))
        .collect();
    Ok(axum::Json(DeviceGroupPreview {
        matching,
        items: ids
            .iter()
            .filter_map(|id| devices.remove(id))
            .map(|d| DeviceView::new(d, &rmm.agents))
            .collect(),
    }))
}

/// Checks that the actor may change this static group with these devices.
async fn members_of(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
    devices: &[DeviceId],
) -> ApiResult<(DeviceGroup, Vec<String>)> {
    let group = changeable(conn, current, id).await?;
    if group.rules.is_some() {
        return Err(ApiError::conflict(
            "group_is_dynamic",
            "The rules of a dynamic group decide which devices are in it.",
        ));
    }
    let found = db::devices::get_many(&mut *conn, devices).await?;
    let seen = found.iter().filter(|d| {
        current
            .authorize(Action::DeviceRead, Resource::Company(d.company_id))
            .is_ok()
    });
    if seen.count() != devices.len() {
        return Err(no_such_device());
    }
    Ok((
        group,
        found.into_iter().map(|d| d.facts.host_name).collect(),
    ))
}

/// What the audit log says of devices that joined or left.
fn moved(group: &DeviceGroup, devices: &[DeviceId], names: &[String]) -> serde_json::Value {
    serde_json::json!({ "group": group.name, "devices": some_of(names), "device_ids": devices })
}

/// Put devices into a static group.
#[utoipa::path(
    post,
    path = "/rmm/groups/{id}/devices",
    tag = "rmm",
    operation_id = "addGroupDevices",
    params(("id" = String, Path, description = "Group id or short id")),
    request_body = GroupDevices,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "They are in it"),
        (status = FORBIDDEN, description = "Needs device_groups.manage, and for a group of all \
            companies access to them",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such group or device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The group is dynamic (`group_is_dynamic`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "A device is outside the group's scope",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn add_devices(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<GroupDevices>,
) -> ApiResult<StatusCode> {
    let devices = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let (group, names) = members_of(&mut tx, &current, &id, &devices).await?;
    let changes = db::device_groups::add(&mut tx, &group, &devices)
        .await
        .map_err(refused)?;
    if !changes.is_empty() {
        let detail = moved(&group, &devices, &names);
        db::audit::record(
            &mut *tx,
            &entry(&current, ip, "device_group.add_devices", &group, detail),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.groups_changed(changes);
    Ok(StatusCode::NO_CONTENT)
}

/// Take devices out of a static group.
#[utoipa::path(
    post,
    path = "/rmm/groups/{id}/devices/remove",
    tag = "rmm",
    operation_id = "removeGroupDevices",
    params(("id" = String, Path, description = "Group id or short id")),
    request_body = GroupDevices,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "They are not in it"),
        (status = FORBIDDEN, description = "Needs device_groups.manage, and for a group of all \
            companies access to them",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such group or device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The group is dynamic (`group_is_dynamic`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn remove_devices(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<GroupDevices>,
) -> ApiResult<StatusCode> {
    let devices = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let (group, names) = members_of(&mut tx, &current, &id, &devices).await?;
    let changes = db::device_groups::remove(&mut tx, group.id, &devices).await?;
    if !changes.is_empty() {
        let detail = moved(&group, &devices, &names);
        db::audit::record(
            &mut *tx,
            &entry(&current, ip, "device_group.remove_devices", &group, detail),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.groups_changed(changes);
    Ok(StatusCode::NO_CONTENT)
}

/// What uses a group, of what you can access.
#[utoipa::path(
    get,
    path = "/rmm/groups/{id}/used-by",
    tag = "rmm",
    operation_id = "getDeviceGroupUsers",
    params(("id" = String, Path, description = "Group id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "What uses it", body = GroupUserList),
        (status = NOT_FOUND, description = "No such group",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn used_by(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<GroupUserList>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let group = visible(&mut conn, &current, &id).await?;
    // Whoever sees the group sees the tasks that are for it.
    let seen: HashSet<DeviceGroupId> =
        db::device_groups::list(&mut *conn, current.companies().as_deref())
            .await?
            .into_iter()
            .map(|g| g.id)
            .collect();
    let items = db::device_groups::uses(&mut conn, group.id)
        .await?
        .into_iter()
        .filter(|u| u.kind != UserKind::Group || seen.contains(&DeviceGroupId::from_uuid(u.id)))
        .map(|u| GroupUser {
            kind: match u.kind {
                UserKind::ScheduledTask => GroupUserKind::ScheduledTask,
                UserKind::Group => GroupUserKind::Group,
                UserKind::Exclusion => GroupUserKind::Exclusion,
            },
            id: u.id,
            short_id: u.short_id,
            name: u.name,
        })
        .collect();
    Ok(axum::Json(GroupUserList { items }))
}

/// The groups a device is in, by name.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/groups",
    tag = "rmm",
    operation_id = "listGroupsOfDevice",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The groups", body = DeviceGroupList),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn of_device(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceGroupList>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    // Their scopes hold the device, so whoever sees it sees them.
    let counts = db::device_groups::counts(&mut *conn, current.companies().as_deref()).await?;
    let items = db::device_groups::of_device(&mut *conn, device.id)
        .await?
        .into_iter()
        .map(|g| {
            let devices = counts.get(&g.id).copied().unwrap_or_default();
            DeviceGroupView::new(g, devices)
        })
        .collect();
    Ok(axum::Json(DeviceGroupList { items }))
}

impl Rmm {
    /// Tells whoever has to know that devices joined or left groups.
    pub(crate) fn groups_changed(&self, changes: Vec<Change>) {
        if !changes.is_empty() {
            self.publish(Event::Groups(Arc::from(changes)));
        }
    }

    /// Keeps who is in which group current: whoever changed, every second,
    /// and everybody once a day and when the server starts.
    pub(crate) async fn keep_groups(self) {
        let mut all_due = Instant::now();
        loop {
            let all = Instant::now() >= all_due;
            match self.refresh_groups(all).await {
                Ok(done) => {
                    if all {
                        all_due = Instant::now() + ALL_EVERY;
                    }
                    if done {
                        tokio::time::sleep(LOOK_EVERY).await;
                    }
                }
                Err(e) => {
                    tracing::error!(error = %e, "working out who is in which group failed");
                    tokio::time::sleep(LOOK_EVERY * 10).await;
                }
            }
        }
    }

    /// Whether nothing is left to do.
    async fn refresh_groups(&self, all: bool) -> Result<bool, db::Error> {
        let mut tx = self.pool.begin().await?;
        let changed = if all {
            None
        } else {
            let changed = db::device_groups::take_changed(&mut *tx, AT_ONCE).await?;
            if changed.is_empty() {
                return Ok(true);
            }
            Some(changed)
        };
        db::device_groups::lock(&mut tx).await?;
        let changes = db::device_groups::refresh(&mut tx, changed.as_deref()).await?;
        tx.commit().await?;
        self.groups_changed(changes);
        Ok(false)
    }
}
