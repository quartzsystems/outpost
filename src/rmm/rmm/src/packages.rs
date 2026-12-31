// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Packages of policies, and the sites they are assigned to.

use std::{collections::HashMap, net::IpAddr};

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use db::{packages::SitePackage, policies::Affected};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path, Query},
};
use model::{CompanyId, OffsetDateTime, Package, PackageId, PackageInput, PolicyId, SiteId};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    devices::authorize_in,
    policies::{NamedView, some_of},
};

/// The most sites one request assigns a package to.
const MAX_AT_ONCE: usize = 1000;

/// A policy of each kind, for the sites it is assigned to.
#[derive(Debug, Serialize, ToSchema)]
pub struct PackageView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/packages/123456789`.
    pub short_id: i64,
    pub name: String,
    pub description: String,
    /// Null: the default Endpoint policy.
    #[schema(required = true)]
    pub endpoint_policy: Option<NamedView>,
    /// Null: desktops are not patched.
    #[schema(required = true)]
    pub desktop_policy: Option<NamedView>,
    /// Null: servers are not patched.
    #[schema(required = true)]
    pub server_policy: Option<NamedView>,
    /// Null: its devices show nothing, and ask nothing.
    #[schema(required = true)]
    pub communicator_policy: Option<NamedView>,
    /// Applies to every site that has none of its own.
    pub is_default: bool,
    /// The one every instance has. It cannot be deleted.
    pub is_built_in: bool,
    /// How many sites it applies to, of those you can access.
    pub sites: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

impl PackageView {
    fn new(p: Package, sites: i64) -> Self {
        Self {
            id: p.id.as_uuid(),
            short_id: p.short_id,
            name: p.name,
            description: p.description,
            endpoint_policy: p.endpoint.map(Into::into),
            desktop_policy: p.desktop_updates.map(Into::into),
            server_policy: p.server_updates.map(Into::into),
            communicator_policy: p.communicator.map(Into::into),
            is_default: p.is_default,
            is_built_in: p.is_built_in,
            sites,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PackageList {
    pub items: Vec<PackageView>,
}

/// A package as it should be.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SavePackage {
    pub name: String,
    pub description: String,
    /// Null: the default Endpoint policy.
    #[schema(required = true)]
    pub endpoint_policy_id: Option<Uuid>,
    /// Null: desktops are not patched.
    #[schema(required = true)]
    pub desktop_policy_id: Option<Uuid>,
    /// Null: servers are not patched.
    #[schema(required = true)]
    pub server_policy_id: Option<Uuid>,
    /// Null: its devices show nothing, and ask nothing.
    #[schema(required = true)]
    pub communicator_policy_id: Option<Uuid>,
}

impl SavePackage {
    fn validate(self) -> ApiResult<PackageInput> {
        Ok(PackageInput {
            endpoint: self.endpoint_policy_id.map(PolicyId::from_uuid),
            desktop_updates: self.desktop_policy_id.map(PolicyId::from_uuid),
            server_updates: self.server_policy_id.map(PolicyId::from_uuid),
            communicator: self.communicator_policy_id.map(PolicyId::from_uuid),
            ..PackageInput::new(&self.name, &self.description)?
        })
    }
}

fn no_such_package() -> ApiError {
    ApiError::not_found("No such package.")
}

fn no_such_site() -> ApiError {
    ApiError::not_found("No such site.")
}

fn refused(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_package(),
        db::Error::Conflict(_) => {
            ApiError::conflict("name_taken", "Another package has this name.")
        }
        db::Error::Invalid(what) => ApiError::validation(what),
        other => other.into(),
    }
}

async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<PackageId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(PackageId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_package())?;
    db::packages::id_for_short_id(conn, short_id)
        .await
        .map_err(refused)
}

fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    package: PackageId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "package",
        resource_id: Some(package.as_uuid()),
        ip,
        detail,
    }
}

/// How many sites each package applies to, of those the actor can access.
async fn counts(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
) -> ApiResult<HashMap<PackageId, i64>> {
    let mut counts = HashMap::new();
    for site in db::packages::sites(conn, None, current.companies().as_deref()).await? {
        *counts.entry(site.package.id).or_default() += 1;
    }
    Ok(counts)
}

async fn view(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: PackageId,
) -> ApiResult<PackageView> {
    let package = db::packages::get(&mut *conn, id).await.map_err(refused)?;
    let counts = counts(conn, current).await?;
    Ok(PackageView::new(
        package,
        counts.get(&id).copied().unwrap_or_default(),
    ))
}

/// What a package says, for the audit log.
fn describe(p: &Package) -> serde_json::Value {
    let name = |slot: &Option<model::Named<PolicyId>>| slot.as_ref().map(|n| n.name.clone());
    serde_json::json!({
        "name": p.name,
        "description": p.description,
        "endpoint_policy": name(&p.endpoint),
        "desktop_policy": name(&p.desktop_updates),
        "server_policy": name(&p.server_updates),
        "communicator_policy": name(&p.communicator),
    })
}

/// List the instance's packages by name.
#[utoipa::path(
    get,
    path = "/rmm/packages",
    tag = "rmm",
    operation_id = "listPackages",
    security(("session" = [])),
    responses(
        (status = OK, description = "The packages", body = PackageList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<PackageList>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let counts = counts(&mut conn, &current).await?;
    let items = db::packages::list(&mut *conn)
        .await?
        .into_iter()
        .map(|p| {
            let sites = counts.get(&p.id).copied().unwrap_or_default();
            PackageView::new(p, sites)
        })
        .collect();
    Ok(axum::Json(PackageList { items }))
}

/// Get one package, by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/packages/{id}",
    tag = "rmm",
    operation_id = "getPackage",
    params(("id" = String, Path, description = "Package id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The package", body = PackageView),
        (status = NOT_FOUND, description = "No such package",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<PackageView>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    Ok(axum::Json(view(&mut conn, &current, id).await?))
}

/// Create a package. It applies nowhere until it is assigned to sites.
#[utoipa::path(
    post,
    path = "/rmm/packages",
    tag = "rmm",
    operation_id = "createPackage",
    request_body = SavePackage,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new package", body = PackageView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Another package has this name (`name_taken`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SavePackage>,
) -> ApiResult<Response> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let package = db::packages::save(&mut tx, PackageId::new(), &input)
        .await
        .map_err(refused)?;
    let detail = describe(&package);
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "package.create", package.id, detail),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    let view = PackageView::new(package, 0);
    Ok((StatusCode::CREATED, axum::Json(view)).into_response())
}

/// Replace a package's name, description and policies. Every device it applies
/// to gets the change within seconds.
#[utoipa::path(
    put,
    path = "/rmm/packages/{id}",
    tag = "rmm",
    operation_id = "updatePackage",
    params(("id" = String, Path, description = "Package id or short id")),
    request_body = SavePackage,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The package as saved", body = PackageView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such package",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Another package has this name (`name_taken`)",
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
    Json(body): Json<SavePackage>,
) -> ApiResult<axum::Json<PackageView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let before = db::packages::get_for_update(&mut tx, id)
        .await
        .map_err(refused)?;
    let after = db::packages::save(&mut tx, id, &input)
        .await
        .map_err(refused)?;
    let (from, to) = (describe(&before), describe(&after));
    if from == to {
        return Ok(axum::Json(view(&mut tx, &current, id).await?));
    }
    let affected = db::policies::affected(&mut *tx, Affected::Package(id)).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    let detail = serde_json::json!({ "package": after.name, "from": from, "to": to });
    db::audit::record(&mut *tx, &entry(&current, ip, "package.update", id, detail)).await?;
    let view = view(&mut tx, &current, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

/// Delete a package that no site uses.
#[utoipa::path(
    delete,
    path = "/rmm/packages/{id}",
    tag = "rmm",
    operation_id = "deletePackage",
    params(("id" = String, Path, description = "Package id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such package",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "It is the built-in package (`package_built_in`), the \
            default (`package_is_default`) or in use (`package_in_use`)",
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
    let package = db::packages::get_for_update(&mut tx, id)
        .await
        .map_err(refused)?;
    if package.is_built_in {
        return Err(ApiError::conflict(
            "package_built_in",
            "The built-in package cannot be deleted.",
        ));
    }
    if package.is_default {
        return Err(ApiError::conflict(
            "package_is_default",
            "This is the default package. Choose another default first.",
        ));
    }
    let sites: Vec<String> = db::packages::sites(&mut *tx, None, None)
        .await?
        .into_iter()
        .filter(|s| s.package.id == id)
        .map(|s| format!("{} ({})", s.site_name, s.company_name))
        .collect();
    if !sites.is_empty() {
        return Err(ApiError::conflict(
            "package_in_use",
            format!("This package is in use at sites: {}.", some_of(&sites)),
        ));
    }
    db::packages::archive(&mut tx, id).await?;
    let detail = serde_json::json!({ "name": package.name });
    db::audit::record(&mut *tx, &entry(&current, ip, "package.delete", id, detail)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Make a package the instance's default: it applies to every site that has
/// none of its own.
#[utoipa::path(
    post,
    path = "/rmm/packages/{id}/default",
    tag = "rmm",
    operation_id = "setDefaultPackage",
    params(("id" = String, Path, description = "Package id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The package", body = PackageView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such package",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn set_default(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<PackageView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let package = db::packages::get_for_update(&mut tx, id)
        .await
        .map_err(refused)?;
    if package.is_default {
        return Ok(axum::Json(view(&mut tx, &current, id).await?));
    }
    db::packages::set_default(&mut tx, id).await?;
    let affected = db::policies::affected(&mut *tx, Affected::DefaultPackage).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    let detail = serde_json::json!({ "name": package.name });
    db::audit::record(
        &mut *tx,
        &entry(&current, ip, "package.set_default", id, detail),
    )
    .await?;
    let view = view(&mut tx, &current, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(axum::Json(view))
}

// Sites.

/// A site and the package that applies to it.
#[derive(Debug, Serialize, ToSchema)]
pub struct SitePackageView {
    pub site_id: Uuid,
    pub site_name: String,
    pub company_id: Uuid,
    pub company_short_id: i64,
    pub company_name: String,
    pub package: NamedView,
    /// It has none of its own: this is the default.
    pub is_default: bool,
    /// How many devices it has.
    pub devices: i64,
}

impl From<SitePackage> for SitePackageView {
    fn from(s: SitePackage) -> Self {
        Self {
            site_id: s.site_id.as_uuid(),
            site_name: s.site_name,
            company_id: s.company_id.as_uuid(),
            company_short_id: s.company_short_id,
            company_name: s.company_name,
            package: s.package.into(),
            is_default: s.is_default,
            devices: s.devices,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SitePackageList {
    pub items: Vec<SitePackageView>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct SitePackagesQuery {
    /// Only the sites of this company.
    pub company_id: Option<Uuid>,
}

/// Every site you can access and the package that applies to it.
#[utoipa::path(
    get,
    path = "/rmm/site-packages",
    tag = "rmm",
    operation_id = "listSitePackages",
    params(SitePackagesQuery),
    security(("session" = [])),
    responses(
        (status = OK, description = "The sites, by company", body = SitePackageList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn sites(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(query): Query<SitePackagesQuery>,
) -> ApiResult<axum::Json<SitePackageList>> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let company = query.company_id.map(CompanyId::from_uuid);
    let items = db::packages::sites(&rmm.pool, company, current.companies().as_deref())
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok(axum::Json(SitePackageList { items }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AssignPackage {
    /// 1 to 1000 sites.
    pub site_ids: Vec<Uuid>,
    /// Null: none of their own, they use the default.
    #[schema(required = true)]
    pub package_id: Option<Uuid>,
}

/// Assign a package to sites, or have them use the default again: all of
/// them, or none if one is refused.
#[utoipa::path(
    put,
    path = "/rmm/site-packages",
    tag = "rmm",
    operation_id = "assignPackage",
    request_body = AssignPackage,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Assigned"),
        (status = FORBIDDEN, description = "Needs policies.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such site",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input, or no such package",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn assign(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<AssignPackage>,
) -> ApiResult<StatusCode> {
    // In order, so that two at once cannot wait for each other.
    let mut sites: Vec<SiteId> = body.site_ids.into_iter().map(SiteId::from_uuid).collect();
    sites.sort_unstable();
    sites.dedup();
    if sites.is_empty() || sites.len() > MAX_AT_ONCE {
        return Err(ApiError::validation(format!(
            "site_ids: must be 1 to {MAX_AT_ONCE}"
        )));
    }
    let package = body.package_id.map(PackageId::from_uuid);
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let name = match package {
        Some(id) => match db::packages::get(&mut *tx, id).await {
            Ok(p) => Some(p.name),
            Err(db::Error::NotFound) => {
                return Err(ApiError::validation("package_id: no such package"));
            }
            Err(e) => return Err(e.into()),
        },
        None => None,
    };
    let mut changed = Vec::new();
    for site in sites {
        let company = db::sites::company_of(&mut *tx, site)
            .await?
            .ok_or_else(no_such_site)?;
        authorize_in(&current, Action::PolicyAssign, company, no_such_site)?;
        let before = db::packages::assign(&mut tx, site, package)
            .await
            .map_err(refused)?;
        if before.as_ref().map(|p| p.id) == package {
            continue;
        }
        changed.push(site);
        db::audit::record(
            &mut *tx,
            &db::audit::Entry {
                actor_id: Some(current.user().id),
                company_id: Some(company),
                action: "package.assign",
                resource_type: "site",
                resource_id: Some(site.as_uuid()),
                ip,
                detail: serde_json::json!({ "from": before.map(|p| p.name), "to": name }),
            },
        )
        .await?;
    }
    if changed.is_empty() {
        return Ok(StatusCode::NO_CONTENT);
    }
    let affected = db::policies::affected(&mut *tx, Affected::Sites(&changed)).await?;
    let closed = db::alerts::close_removed(&mut tx).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.policies_changed(&affected, &closed).await?;
    Ok(StatusCode::NO_CONTENT)
}
