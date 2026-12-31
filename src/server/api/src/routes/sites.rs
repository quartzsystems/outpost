// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A company's sites: list, add, change, delete.

use authz::Action;
use axum::{extract::State, http::StatusCode};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{CompanyId, Site, SiteId};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    AppState,
    routes::companies::{SiteBody, authorize_in, resolve},
};

/// One of a company's sites.
#[derive(Debug, Serialize, ToSchema)]
pub struct SiteView {
    pub id: Uuid,
    pub is_primary: bool,
    /// How many devices it has.
    pub device_count: i64,
    #[serde(flatten)]
    pub address: SiteBody,
}

fn no_such_site() -> ApiError {
    ApiError::not_found("No such site.")
}

fn audit<'a>(
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    action: &'a str,
    site: &Site,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: Some(site.company_id),
        action,
        resource_type: "site",
        resource_id: Some(site.id.as_uuid()),
        ip,
        detail,
    }
}

/// The company if it may be changed: not for an archived one.
async fn changeable(tx: &mut db::PgConnection, company: CompanyId) -> ApiResult<()> {
    if db::companies::get_for_update(tx, company)
        .await?
        .is_archived()
    {
        return Err(ApiError::conflict(
            "archived",
            "Archived companies cannot be changed.",
        ));
    }
    Ok(())
}

/// List a company's sites: the primary one first, then by name.
#[utoipa::path(
    get,
    path = "/companies/{id}/sites",
    tag = "companies",
    operation_id = "listSites",
    params(("id" = String, Path, description = "Company id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The sites", body = Vec<SiteView>),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<Vec<SiteView>>> {
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let company = resolve(&mut conn, &id).await?;
    authorize_in(&current, Action::CompanyRead, company)?;
    let sites = db::sites::list(&mut *conn, company).await?;
    Ok(axum::Json(
        sites
            .into_iter()
            .map(|s| SiteView {
                id: s.site.id.as_uuid(),
                is_primary: s.site.is_primary,
                device_count: s.device_count,
                address: SiteBody::from(&s.site.address),
            })
            .collect(),
    ))
}

/// Add a site to a company. Its first becomes the primary one.
#[utoipa::path(
    post,
    path = "/companies/{id}/sites",
    tag = "companies",
    operation_id = "createSite",
    params(("id" = Uuid, Path, description = "Company id")),
    request_body = SiteBody,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Created", body = SiteView),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The company is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<SiteBody>,
) -> ApiResult<(StatusCode, axum::Json<SiteView>)> {
    let company = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, company)?;
    let address = body.address()?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    changeable(&mut tx, company).await?;
    let site = db::sites::create(&mut tx, company, &address).await?;
    let detail = serde_json::json!({ "name": address.name });
    db::audit::record(&mut *tx, &audit(&current, ip, "site.create", &site, detail)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((
        StatusCode::CREATED,
        axum::Json(SiteView {
            id: site.id.as_uuid(),
            is_primary: site.is_primary,
            device_count: 0,
            address: SiteBody::from(&site.address),
        }),
    ))
}

fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_site(),
        db::Error::Conflict(_) => ApiError::conflict(
            "site_has_devices",
            "This site still has devices. Move them to another site first.",
        ),
        other => other.into(),
    }
}

/// Change a site's name and address.
#[utoipa::path(
    put,
    path = "/companies/{id}/sites/{site_id}",
    tag = "companies",
    operation_id = "updateSite",
    params(("id" = Uuid, Path, description = "Company id"),
           ("site_id" = Uuid, Path, description = "Site id")),
    request_body = SiteBody,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Saved"),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or site",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The company is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path((id, site)): Path<(Uuid, Uuid)>,
    Json(body): Json<SiteBody>,
) -> ApiResult<StatusCode> {
    let company = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, company)?;
    let address = body.address()?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    changeable(&mut tx, company).await?;
    let (before, after) = db::sites::update(&mut tx, company, SiteId::from_uuid(site), &address)
        .await
        .map_err(missing)?;
    if before != after {
        let detail = serde_json::json!({
            "from": SiteBody::from(&before.address),
            "to": SiteBody::from(&after.address),
        });
        db::audit::record(
            &mut *tx,
            &audit(&current, ip, "site.update", &after, detail),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    state.rmm.names_changed();
    Ok(StatusCode::NO_CONTENT)
}

/// Delete a site and revoke its enrollment tokens. Refused with
/// `site_has_devices` while it has devices.
#[utoipa::path(
    delete,
    path = "/companies/{id}/sites/{site_id}",
    tag = "companies",
    operation_id = "deleteSite",
    params(("id" = Uuid, Path, description = "Company id"),
           ("site_id" = Uuid, Path, description = "Site id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company or site",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The site has devices, or the company is archived",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path((id, site)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    let company = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, company)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    changeable(&mut tx, company).await?;
    let site = db::sites::archive(&mut tx, company, SiteId::from_uuid(site))
        .await
        .map_err(missing)?;
    let detail = serde_json::json!({ "name": site.address.name });
    db::audit::record(&mut *tx, &audit(&current, ip, "site.delete", &site, detail)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
