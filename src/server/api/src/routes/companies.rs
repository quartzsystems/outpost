// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Client companies: list, create, get, update, archive; and their logos.

use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
};
use db::PgConnection;
use model::{
    Address, AddressInput, Avatar, Company, CompanyId, CompanyPatch, NewCompany, OffsetDateTime,
};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use authz::{Action, Resource};

use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path, Query},
};

use crate::AppState;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// A client company.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/companies/123456789`.
    pub short_id: i64,
    pub name: String,
    pub short_name: Option<String>,
    pub description: String,
    /// Where to fetch the logo; changes with the logo. Absent without one.
    #[schema(required = true)]
    pub logo_url: Option<String>,
    pub site_count: i64,
    /// Not counting archived ones.
    pub device_count: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Set when the company is archived.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub archived_at: Option<OffsetDateTime>,
}

/// The URL of a company's logo as of `updated_at`.
fn logo_url(id: CompanyId, updated_at: OffsetDateTime) -> String {
    format!(
        "/api/v1/companies/{id}/logo?v={}",
        updated_at.unix_timestamp_nanos() / 1_000_000
    )
}

impl From<db::companies::CompanyRow> for CompanyView {
    fn from(r: db::companies::CompanyRow) -> Self {
        let o = r.company;
        Self {
            id: o.id.as_uuid(),
            short_id: o.short_id,
            name: o.name,
            short_name: o.short_name,
            description: o.description,
            logo_url: o.logo_updated_at.map(|at| logo_url(o.id, at)),
            site_count: r.site_count,
            device_count: r.device_count,
            created_at: o.created_at,
            updated_at: o.updated_at,
            archived_at: o.archived_at,
        }
    }
}

/// A site's name and postal address. Blank optional fields are empty.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteBody {
    pub name: String,
    pub address_1: String,
    #[serde(default)]
    pub address_2: String,
    #[serde(default)]
    pub city: String,
    /// State, province or region.
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub postal_code: String,
    /// ISO 3166-1 alpha-2 code, such as `US`.
    #[serde(default)]
    pub country: Option<String>,
}

impl SiteBody {
    pub(crate) fn address(&self) -> Result<Address, model::ValidationError> {
        Address::new(AddressInput {
            name: &self.name,
            address_1: &self.address_1,
            address_2: &self.address_2,
            city: &self.city,
            region: &self.region,
            postal_code: &self.postal_code,
            country: self.country.as_deref(),
        })
    }

    /// [`SiteBody::address`] of the primary site in a company's body.
    fn primary(&self) -> Result<Address, model::ValidationError> {
        self.address().map_err(|e| {
            model::ValidationError::new("primary_site", format!("{}: {}", e.field, e.message))
        })
    }
}

impl From<&Address> for SiteBody {
    fn from(a: &Address) -> Self {
        Self {
            name: a.name.clone(),
            address_1: a.address_1.clone(),
            address_2: a.address_2.clone(),
            city: a.city.clone(),
            region: a.region.clone(),
            postal_code: a.postal_code.clone(),
            country: a.country.clone(),
        }
    }
}

/// A company with its primary site.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyDetail {
    #[serde(flatten)]
    pub company: CompanyView,
    #[schema(required = true)]
    pub primary_site: Option<SiteBody>,
}

/// One page of companies.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyPage {
    pub items: Vec<CompanyView>,
    /// How many companies match the search.
    pub matching: i64,
    /// How many companies you can access, without the search.
    pub total: i64,
}

/// The column to sort by.
#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    Name,
    Sites,
    Devices,
    CreatedAt,
    /// By when its own details last changed.
    UpdatedAt,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListParams {
    /// Words that must each appear in the name or short name.
    pub q: Option<String>,
    /// Sort column (default name).
    #[param(inline)]
    pub sort: Option<SortBy>,
    /// Sort order (default asc).
    #[param(inline)]
    pub order: Option<SortOrder>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
    /// Include archived companies (default false).
    pub include_archived: Option<bool>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateCompany {
    pub name: String,
    pub short_name: Option<String>,
    #[serde(default)]
    pub description: String,
    pub primary_site: Option<SiteBody>,
}

/// Partial update: omitted fields are unchanged; `null` clears an optional
/// one. `primary_site` replaces the primary site's address.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCompany {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub short_name: Option<Option<String>>,
    pub description: Option<String>,
    pub primary_site: Option<SiteBody>,
}

/// Distinguishes an explicit `null` (`Some(None)`) from an absent field (`None`).
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn audit<'a>(
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    action: &'a str,
    company: CompanyId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: Some(company),
        action,
        resource_type: "company",
        resource_id: Some(company.as_uuid()),
        ip,
        detail,
    }
}

/// Reads a company id from the path: its id or its short id.
pub(crate) async fn resolve(conn: &mut PgConnection, id: &str) -> ApiResult<CompanyId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(CompanyId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_company())?;
    db::companies::id_for_short_id(conn, short_id)
        .await
        .map_err(|e| match e {
            db::Error::NotFound => no_such_company(),
            other => other.into(),
        })
}

pub(crate) fn no_such_company() -> ApiError {
    ApiError::not_found("No such company.")
}

/// Checks `action` on a company. One the actor cannot access does not
/// exist for them (404); one they can see
/// but may not act on is 403.
pub(crate) fn authorize_in(
    current: &CurrentSession,
    action: Action,
    company: CompanyId,
) -> ApiResult<()> {
    current
        .authorize(Action::CompanyRead, Resource::Company(company))
        .map_err(|_| no_such_company())?;
    current.authorize(action, Resource::Company(company))
}

async fn detail(conn: &mut PgConnection, id: CompanyId) -> ApiResult<CompanyDetail> {
    let row = db::companies::row(&mut *conn, id).await?;
    let site: Option<model::Site> = db::companies::primary_site(&mut *conn, id).await?;
    Ok(CompanyDetail {
        company: CompanyView::from(row),
        primary_site: site.as_ref().map(|l| SiteBody::from(&l.address)),
    })
}

/// List the companies you can access, a page at a time.
#[utoipa::path(
    get,
    path = "/companies",
    tag = "companies",
    operation_id = "listCompanies",
    params(ListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of companies", body = CompanyPage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(params): Query<ListParams>,
) -> ApiResult<axum::Json<CompanyPage>> {
    current.authorize(Action::CompanyList, Resource::Instance)?;

    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    let only = current.companies();
    let search = params.q.unwrap_or_default();
    let query = db::companies::ListQuery {
        only: only.as_deref(),
        search: &search,
        sort: match params.sort.unwrap_or_default() {
            SortBy::Name => db::companies::Sort::Name,
            SortBy::Sites => db::companies::Sort::Sites,
            SortBy::Devices => db::companies::Sort::Devices,
            SortBy::CreatedAt => db::companies::Sort::Created,
            SortBy::UpdatedAt => db::companies::Sort::Updated,
        },
        descending: matches!(params.order, Some(SortOrder::Desc)),
        include_archived: params.include_archived.unwrap_or(false),
        offset: i64::from(params.offset.unwrap_or(0)),
        limit: i64::from(limit),
    };
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let page = db::companies::list(&mut conn, &query).await?;
    Ok(axum::Json(CompanyPage {
        items: page.rows.into_iter().map(CompanyView::from).collect(),
        matching: page.matching,
        total: page.total,
    }))
}

/// Create a company, with its primary site if given.
#[utoipa::path(
    post,
    path = "/companies",
    tag = "companies",
    operation_id = "createCompany",
    request_body = CreateCompany,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Created", body = CompanyDetail,
            headers(("location" = String, description = "URL of the new company"))),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<CreateCompany>,
) -> ApiResult<impl IntoResponse> {
    current.authorize(Action::CompanyCreate, Resource::Instance)?;
    let new = NewCompany::new(&body.name, body.short_name.as_deref())?
        .with_description(&body.description)?;
    let address = body
        .primary_site
        .as_ref()
        .map(SiteBody::primary)
        .transpose()?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let company = db::companies::create(&mut tx, &new).await?;
    db::companies::add_to_auto_groups(&mut *tx, company.id).await?;
    if let Some(address) = &address {
        db::companies::set_primary_site(&mut tx, company.id, address).await?;
    }
    db::audit::record(
        &mut *tx,
        &audit(
            &current,
            ip,
            "company.create",
            company.id,
            serde_json::json!({
                "name": company.name,
                "short_name": company.short_name,
                "primary_site": address.as_ref().map(|a| &a.name),
            }),
        ),
    )
    .await?;
    let view = detail(&mut tx, company.id).await?;
    tx.commit().await.map_err(ApiError::internal)?;

    Ok((
        StatusCode::CREATED,
        AppendHeaders([(
            header::LOCATION,
            format!("/api/v1/companies/{}", company.id),
        )]),
        axum::Json(view),
    ))
}

/// Get one company, by id or short id.
#[utoipa::path(
    get,
    path = "/companies/{id}",
    tag = "companies",
    operation_id = "getCompany",
    params(("id" = String, Path, description = "Company id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The company", body = CompanyDetail),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<CompanyDetail>> {
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    authorize_in(&current, Action::CompanyRead, id)?;
    Ok(axum::Json(detail(&mut conn, id).await?))
}

/// Update a company.
#[utoipa::path(
    patch,
    path = "/companies/{id}",
    tag = "companies",
    operation_id = "updateCompany",
    params(("id" = Uuid, Path, description = "Company id")),
    request_body = UpdateCompany,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Updated", body = CompanyDetail),
        (status = NOT_FOUND, description = "No such company",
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
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCompany>,
) -> ApiResult<axum::Json<CompanyDetail>> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, id)?;
    let patch = CompanyPatch::new(
        body.name.as_deref(),
        body.short_name.as_ref().map(|s| s.as_deref()),
    )?
    .with_description(body.description.as_deref())?;
    let address = body
        .primary_site
        .as_ref()
        .map(SiteBody::primary)
        .transpose()?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let before = db::companies::get_for_update(&mut *tx, id).await?;
    if before.is_archived() {
        return Err(ApiError::conflict(
            "archived",
            "Archived companies cannot be changed.",
        ));
    }
    let next = patch.apply(&before);
    let mut changes = serde_json::Map::new();
    if next != before {
        let after = db::companies::update(&mut tx, &next).await?;
        changes = company_changes(&before, &after);
    }
    if let Some(address) = &address {
        let old = db::companies::primary_site(&mut *tx, id).await?;
        if old.as_ref().map(|l| &l.address) != Some(address) {
            db::companies::set_primary_site(&mut tx, id, address).await?;
            changes.insert(
                "primary_site".into(),
                serde_json::json!({
                    "from": old.map(|l| SiteBody::from(&l.address)),
                    "to": SiteBody::from(address),
                }),
            );
        }
    }
    if !changes.is_empty() {
        db::audit::record(
            &mut *tx,
            &audit(
                &current,
                ip,
                "company.update",
                id,
                serde_json::Value::Object(changes),
            ),
        )
        .await?;
    }
    let view = detail(&mut tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    state.rmm.names_changed();
    Ok(axum::Json(view))
}

fn company_changes(
    before: &Company,
    after: &Company,
) -> serde_json::Map<String, serde_json::Value> {
    let mut changes = serde_json::Map::new();
    let mut note = |field: &str, from: serde_json::Value, to: serde_json::Value| {
        if from != to {
            changes.insert(field.into(), serde_json::json!({ "from": from, "to": to }));
        }
    };
    note(
        "name",
        before.name.clone().into(),
        after.name.clone().into(),
    );
    note(
        "short_name",
        serde_json::json!(before.short_name),
        serde_json::json!(after.short_name),
    );
    note(
        "description",
        before.description.clone().into(),
        after.description.clone().into(),
    );
    changes
}

/// Archive a company. Archived companies are kept, hidden from lists
/// by default, and read-only.
#[utoipa::path(
    post,
    path = "/companies/{id}/archive",
    tag = "companies",
    operation_id = "archiveCompany",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Archived", body = CompanyDetail),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "Already archived",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn archive(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<CompanyDetail>> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyArchive, id)?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let before = db::companies::get_for_update(&mut *tx, id).await?;
    if before.is_archived() {
        return Err(ApiError::conflict(
            "already_archived",
            "The company is already archived.",
        ));
    }
    db::companies::archive(&mut tx, id).await?;
    db::audit::record(
        &mut *tx,
        &audit(&current, ip, "company.archive", id, serde_json::json!({})),
    )
    .await?;
    let view = detail(&mut tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view))
}

// Logos.

/// A company's logo. The URL comes from `logo_url` and changes with the
/// logo, so the response may be cached for good.
#[utoipa::path(
    get,
    path = "/companies/{id}/logo",
    tag = "companies",
    operation_id = "getCompanyLogo",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The logo",
            content(
                (Vec<u8> = "image/png"),
                (Vec<u8> = "image/jpeg"),
                (Vec<u8> = "image/webp"),
            )),
        (status = NOT_FOUND, description = "No such company, or it has no logo",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn logo(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyRead, id)?;
    let stored = db::companies::logo(&state.pool, id)
        .await?
        .ok_or_else(|| ApiError::not_found("This company has no logo."))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(stored.format.content_type()),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=31536000, immutable"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; sandbox"),
            ),
        ],
        stored.data,
    )
        .into_response())
}

/// Set or replace a company's logo. The body is the image itself: PNG,
/// JPEG or WebP, at most 512 KiB. The format is read from the file.
#[utoipa::path(
    put,
    path = "/companies/{id}/logo",
    tag = "companies",
    operation_id = "setCompanyLogo",
    params(("id" = Uuid, Path, description = "Company id")),
    request_body(
        description = "The image file",
        content(
            (Vec<u8> = "image/png"),
            (Vec<u8> = "image/jpeg"),
            (Vec<u8> = "image/webp"),
        )
    ),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The company, with the new logo_url", body = CompanyDetail),
        (status = CONFLICT, description = "The company is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = PAYLOAD_TOO_LARGE, description = "The image is larger than 512 KiB",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "The file is not a PNG, JPEG or WebP image",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn set_logo(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    body: Body,
) -> ApiResult<axum::Json<CompanyDetail>> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, id)?;
    let data = axum::body::to_bytes(body, model::MAX_AVATAR_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                format!(
                    "The image is larger than {} KiB.",
                    model::MAX_AVATAR_BYTES / 1024
                ),
            )
        })?;
    let image = Avatar::new(data.to_vec())?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    if db::companies::get_for_update(&mut *tx, id)
        .await?
        .is_archived()
    {
        return Err(ApiError::conflict(
            "archived",
            "Archived companies cannot be changed.",
        ));
    }
    db::companies::set_logo(&mut *tx, id, &image).await?;
    db::audit::record(
        &mut *tx,
        &audit(
            &current,
            ip,
            "company.logo_set",
            id,
            serde_json::json!({
                "content_type": image.format().content_type(),
                "bytes": image.data().len(),
            }),
        ),
    )
    .await?;
    let view = detail(&mut tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view))
}

/// Remove a company's logo. Succeeds whether or not it had one.
#[utoipa::path(
    delete,
    path = "/companies/{id}/logo",
    tag = "companies",
    operation_id = "removeCompanyLogo",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "The company has no logo"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn remove_logo(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let id = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, id)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    db::companies::get_for_update(&mut *tx, id).await?;
    if db::companies::remove_logo(&mut *tx, id).await? {
        db::audit::record(
            &mut *tx,
            &audit(
                &current,
                ip,
                "company.logo_remove",
                id,
                serde_json::json!({}),
            ),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
