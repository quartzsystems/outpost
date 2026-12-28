// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Exclusions: updates no policy installs on the devices they are assigned
//! to. Which devices those are follows in [`patching`](crate::patching).

use std::net::IpAddr;

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{
    CompanyId, DeviceGroupId, DeviceId, Exclusion, ExclusionId, ExclusionInput, ExclusionTarget,
    ExclusionTargetInput, OffsetDateTime, SiteId,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{Rmm, jobs::StartedBy};

/// The most exclusions one request deletes.
const MAX_AT_ONCE: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentKind {
    Company,
    Site,
    Group,
    Device,
}

/// What an exclusion is assigned to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AssignmentView {
    pub kind: AssignmentKind,
    pub id: Uuid,
    pub name: String,
    /// The company it is, or is in; null for a group of all companies.
    #[schema(required = true)]
    pub company_id: Option<Uuid>,
    #[schema(required = true)]
    pub company_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignmentInput {
    pub kind: AssignmentKind,
    pub id: Uuid,
}

const fn split(target: ExclusionTargetInput) -> (AssignmentKind, Uuid) {
    match target {
        ExclusionTargetInput::Company(id) => (AssignmentKind::Company, id.as_uuid()),
        ExclusionTargetInput::Site(id) => (AssignmentKind::Site, id.as_uuid()),
        ExclusionTargetInput::Group(id) => (AssignmentKind::Group, id.as_uuid()),
        ExclusionTargetInput::Device(id) => (AssignmentKind::Device, id.as_uuid()),
    }
}

impl From<AssignmentInput> for ExclusionTargetInput {
    fn from(a: AssignmentInput) -> Self {
        match a.kind {
            AssignmentKind::Company => Self::Company(CompanyId::from_uuid(a.id)),
            AssignmentKind::Site => Self::Site(SiteId::from_uuid(a.id)),
            AssignmentKind::Group => Self::Group(DeviceGroupId::from_uuid(a.id)),
            AssignmentKind::Device => Self::Device(DeviceId::from_uuid(a.id)),
        }
    }
}

/// Windows updates that no policy installs on the devices this is assigned
/// to.
#[derive(Debug, Serialize, ToSchema)]
pub struct ExclusionView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
    pub note: String,
    /// KB numbers.
    pub kbs: Vec<i32>,
    /// Assigned to all companies; then there are no others.
    pub everywhere: bool,
    /// Those you can access. Without any, and any hidden, it applies nowhere.
    pub assignments: Vec<AssignmentView>,
    /// How many there are that you cannot access.
    pub hidden_assignments: usize,
    /// Whether you may change and delete it: that needs access to everything
    /// it is assigned to.
    pub can_manage: bool,
    pub created_by: StartedBy,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExclusionList {
    pub items: Vec<ExclusionView>,
}

/// An exclusion as it should be.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveExclusion {
    pub name: String,
    pub note: String,
    /// Such as "KB5034441"; the letters may be left out.
    pub kbs: Vec<String>,
    /// Assign it to all companies, and to nothing else. Needs access to all
    /// of them.
    pub everywhere: bool,
    pub assignments: Vec<AssignmentInput>,
}

impl SaveExclusion {
    fn validate(self) -> ApiResult<ExclusionInput> {
        let targets = self.assignments.into_iter().map(Into::into).collect();
        Ok(ExclusionInput::new(
            &self.name,
            &self.note,
            &self.kbs,
            self.everywhere,
            targets,
        )?)
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteExclusions {
    pub ids: Vec<Uuid>,
}

fn no_such_exclusion() -> ApiError {
    ApiError::not_found("No such exclusion.")
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_exclusion(),
        other => other.into(),
    }
}

/// What a target is to `authorize`.
fn place(target: &ExclusionTarget) -> Resource {
    target
        .company
        .as_ref()
        .map_or(Resource::Instance, |(id, _)| Resource::Company(*id))
}

fn sees(current: &CurrentSession, target: &ExclusionTarget) -> bool {
    current
        .authorize(Action::ExclusionRead, place(target))
        .is_ok()
}

/// Whether the actor may see an exclusion: any of what it is assigned to, or
/// one that is assigned to nothing if they could have made it.
fn visible(current: &CurrentSession, x: &Exclusion) -> bool {
    if x.targets.is_empty() && !x.everywhere {
        return current
            .authorize(Action::ExclusionCreate, Resource::Instance)
            .is_ok();
    }
    x.everywhere || x.targets.iter().any(|t| sees(current, t))
}

/// Changing one needs access to everything it is assigned to.
fn manageable(current: &CurrentSession, x: &Exclusion) -> ApiResult<()> {
    current.authorize(Action::ExclusionCreate, Resource::Instance)?;
    if x.everywhere {
        current.authorize(Action::ExclusionManage, Resource::Instance)?;
    }
    for target in &x.targets {
        current.authorize(Action::ExclusionManage, place(target))?;
    }
    Ok(())
}

fn view(current: &CurrentSession, x: Exclusion) -> ExclusionView {
    let can_manage = manageable(current, &x).is_ok();
    let all = x.targets.len();
    let assignments: Vec<AssignmentView> = x
        .targets
        .into_iter()
        .filter(|t| sees(current, t))
        .map(|t| {
            let (kind, id) = split(t.target);
            let (company_id, company_name) = t.company.unzip();
            AssignmentView {
                kind,
                id,
                name: t.name,
                company_id: company_id.map(|c| c.as_uuid()),
                company_name,
            }
        })
        .collect();
    ExclusionView {
        id: x.id.as_uuid(),
        short_id: x.short_id,
        name: x.name,
        note: x.note,
        kbs: x.kbs.into_iter().map(|kb| kb.0).collect(),
        everywhere: x.everywhere,
        hidden_assignments: all - assignments.len(),
        assignments,
        can_manage,
        created_by: StartedBy {
            id: x.created_by.0.as_uuid(),
            name: x.created_by.1,
        },
        created_at: x.created_at,
        updated_at: x.updated_at,
    }
}

/// One that the actor may change, once nobody else changes it or a group.
async fn changeable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: Uuid,
) -> ApiResult<Exclusion> {
    let x = db::exclusions::get_for_update(conn, ExclusionId::from_uuid(id))
        .await
        .map_err(missing)?;
    if !visible(current, &x) {
        return Err(no_such_exclusion());
    }
    manageable(current, &x)?;
    Ok(x)
}

/// Stores it, as far as the actor may and it makes sense.
async fn save(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: ExclusionId,
    input: &ExclusionInput,
) -> ApiResult<Exclusion> {
    let nowhere = || ApiError::validation("assignments: some of them do not exist");
    let saved = db::exclusions::save(&mut *conn, id, input, current.user().id)
        .await
        .map_err(|e| match e {
            db::Error::Invalid(_) => nowhere(),
            other => other.into(),
        })?;
    if !saved.targets.iter().all(|t| sees(current, t)) {
        return Err(nowhere());
    }
    manageable(current, &saved)?;
    if db::device_groups::exclusions_go_round(conn).await? {
        return Err(ApiError::validation(
            "assignments: the rules of a group look at Update Compliance, which an exclusion \
             changes",
        ));
    }
    Ok(saved)
}

fn describe(x: &Exclusion) -> serde_json::Value {
    let assignments: Vec<_> = x
        .targets
        .iter()
        .map(|t| {
            let (kind, id) = split(t.target);
            serde_json::json!({ "kind": kind, "id": id, "name": t.name })
        })
        .collect();
    serde_json::json!({
        "name": x.name,
        "note": x.note,
        "kbs": x.kbs.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "everywhere": x.everywhere,
        "assignments": assignments,
    })
}

fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    x: &Exclusion,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    // Of one company if all of it is.
    let mut companies = x.targets.iter().map(|t| t.company.as_ref().map(|c| c.0));
    let first = companies.next().flatten();
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: first.filter(|_| companies.all(|c| c == first)),
        action,
        resource_type: "update_exclusion",
        resource_id: Some(x.id.as_uuid()),
        ip,
        detail,
    }
}

/// List the exclusions that are assigned to anything you can access, by name.
#[utoipa::path(
    get,
    path = "/rmm/exclusions",
    tag = "rmm",
    operation_id = "listExclusions",
    security(("session" = [])),
    responses(
        (status = OK, description = "The exclusions", body = ExclusionList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<ExclusionList>> {
    current.authorize(Action::ExclusionList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let items = db::exclusions::list(&mut conn)
        .await?
        .into_iter()
        .filter(|x| visible(&current, x))
        .map(|x| view(&current, x))
        .collect();
    Ok(axum::Json(ExclusionList { items }))
}

/// Get one exclusion.
#[utoipa::path(
    get,
    path = "/rmm/exclusions/{id}",
    tag = "rmm",
    operation_id = "getExclusion",
    params(("id" = Uuid, Path, description = "Exclusion id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The exclusion", body = ExclusionView),
        (status = NOT_FOUND, description = "No such exclusion",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<ExclusionView>> {
    current.authorize(Action::ExclusionList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let x = db::exclusions::get(&mut conn, ExclusionId::from_uuid(id))
        .await
        .map_err(missing)?;
    if !visible(&current, &x) {
        return Err(no_such_exclusion());
    }
    Ok(axum::Json(view(&current, x)))
}

/// Create an exclusion. The devices it is assigned to heed it within seconds.
#[utoipa::path(
    post,
    path = "/rmm/exclusions",
    tag = "rmm",
    operation_id = "createExclusion",
    request_body = SaveExclusion,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new exclusion", body = ExclusionView),
        (status = FORBIDDEN, description = "Needs patching.manage, and access to everything it is \
            assigned to",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SaveExclusion>,
) -> ApiResult<Response> {
    current.authorize(Action::ExclusionCreate, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    db::device_groups::lock(&mut tx).await?;
    let x = save(&mut tx, &current, ExclusionId::new(), &input).await?;
    let detail = describe(&x);
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "update_exclusion.create", &x, detail),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, axum::Json(view(&current, x))).into_response())
}

/// Replace an exclusion with its assignments.
#[utoipa::path(
    put,
    path = "/rmm/exclusions/{id}",
    tag = "rmm",
    operation_id = "updateExclusion",
    params(("id" = Uuid, Path, description = "Exclusion id")),
    request_body = SaveExclusion,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The exclusion as saved", body = ExclusionView),
        (status = FORBIDDEN, description = "Needs patching.manage, and access to everything it is \
            and was assigned to",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such exclusion",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<SaveExclusion>,
) -> ApiResult<axum::Json<ExclusionView>> {
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    db::device_groups::lock(&mut tx).await?;
    let before = changeable(&mut tx, &current, id).await?;
    let after = save(&mut tx, &current, before.id, &input).await?;
    let (from, to) = (describe(&before), describe(&after));
    if from != to {
        let detail = serde_json::json!({ "exclusion": after.name, "from": from, "to": to });
        db::audit::record(
            &mut *tx,
            &entry(&current, ip, "update_exclusion.update", &after, detail),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view(&current, after)))
}

/// Delete exclusions: all of these, or none.
#[utoipa::path(
    post,
    path = "/rmm/exclusions/delete",
    tag = "rmm",
    operation_id = "deleteExclusions",
    request_body = DeleteExclusions,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs patching.manage, and access to everything they \
            are assigned to",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "One of them does not exist",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "None or too many",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<DeleteExclusions>,
) -> ApiResult<StatusCode> {
    let mut ids = body.ids;
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > MAX_AT_ONCE {
        return Err(ApiError::validation(format!(
            "ids: must be 1 to {MAX_AT_ONCE}"
        )));
    }
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    db::device_groups::lock(&mut tx).await?;
    for id in ids {
        let x = changeable(&mut tx, &current, id).await?;
        db::exclusions::delete(&mut *tx, x.id).await?;
        let detail = describe(&x);
        db::audit::record(
            &mut *tx,
            &entry(&current, ip, "update_exclusion.delete", &x, detail),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
