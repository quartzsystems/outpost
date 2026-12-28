// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Client companies: list, create, get, update, archive; their logos,
//! types and statuses; and each user's favorites and recents.

use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
};
use db::{PgConnection, companies::LabelKind};
use model::{
    Address, AddressInput, Avatar, Company, CompanyId, CompanyPatch, CompanyStatusId,
    CompanyTypeId, NewCompany, OffsetDateTime, company_label_name,
};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use authz::{Action, Resource};

use crate::{
    AppState,
    error::{ApiError, ApiResult, Problem},
    extract::{Json, Path, Query},
    session::{ClientIp, CurrentSession},
};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// A company type or status.
#[derive(Debug, Serialize, ToSchema)]
pub struct LabelView {
    pub id: Uuid,
    pub name: String,
}

/// A client company, as the signed-in user sees it.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyView {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/companies/123456789`.
    pub short_id: i64,
    pub name: String,
    pub short_name: Option<String>,
    #[serde(rename = "type")]
    #[schema(required = true)]
    pub company_type: Option<LabelView>,
    #[schema(required = true)]
    pub status: Option<LabelView>,
    pub description: String,
    /// Where to fetch the logo; changes with the logo. Absent without one.
    #[schema(required = true)]
    pub logo_url: Option<String>,
    /// Whether it is one of your favorites.
    pub favorite: bool,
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
            company_type: o.type_id.zip(r.type_name).map(|(id, name)| LabelView {
                id: id.as_uuid(),
                name,
            }),
            status: o.status_id.zip(r.status_name).map(|(id, name)| LabelView {
                id: id.as_uuid(),
                name,
            }),
            description: o.description,
            logo_url: o.logo_updated_at.map(|at| logo_url(o.id, at)),
            favorite: r.favorite,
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
    fn address(&self) -> Result<Address, model::ValidationError> {
        Address::new(AddressInput {
            name: &self.name,
            address_1: &self.address_1,
            address_2: &self.address_2,
            city: &self.city,
            region: &self.region,
            postal_code: &self.postal_code,
            country: self.country.as_deref(),
        })
        .map_err(|e| {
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
    Type,
    Status,
    /// Your favorites first.
    Favorite,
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
    /// Words that must each appear in the name, short name, type or status.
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
    pub type_id: Option<Uuid>,
    pub status_id: Option<Uuid>,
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
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<Uuid>)]
    pub type_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<Uuid>)]
    pub status_id: Option<Option<Uuid>>,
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

/// The companies the user may access; `None` for all of them.
fn accessible(current: &CurrentSession) -> Option<Vec<CompanyId>> {
    match &current.access().companies {
        model::CompanyAccess::All => None,
        model::CompanyAccess::Only(companies) => Some(companies.iter().copied().collect()),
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

/// Maps an unknown type or status to a validation error.
fn label_problem(e: db::Error) -> ApiError {
    match e {
        db::Error::Invalid(what) => ApiError::validation(format!("{what}.")),
        other => other.into(),
    }
}

async fn detail(
    conn: &mut PgConnection,
    id: CompanyId,
    current: &CurrentSession,
) -> ApiResult<CompanyDetail> {
    let row = db::companies::row(&mut *conn, id, current.user().id).await?;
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
    let only = accessible(&current);
    let search = params.q.unwrap_or_default();
    let query = db::companies::ListQuery {
        viewer: current.user().id,
        only: only.as_deref(),
        search: &search,
        sort: match params.sort.unwrap_or_default() {
            SortBy::Name => db::companies::Sort::Name,
            SortBy::Type => db::companies::Sort::Type,
            SortBy::Status => db::companies::Sort::Status,
            SortBy::Favorite => db::companies::Sort::Favorite,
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
    let new = NewCompany::new(&body.name, body.short_name.as_deref())?.with_details(
        body.type_id.map(CompanyTypeId::from_uuid),
        body.status_id.map(CompanyStatusId::from_uuid),
        &body.description,
    )?;
    let address = body
        .primary_site
        .as_ref()
        .map(SiteBody::address)
        .transpose()?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    db::companies::check_offered(&mut tx, new.type_id, new.status_id)
        .await
        .map_err(label_problem)?;
    let company = db::companies::create(&mut tx, &new)
        .await
        .map_err(label_problem)?;
    db::companies::add_to_auto_groups(&mut *tx, company.id).await?;
    if let Some(address) = &address {
        db::companies::set_primary_site(&mut tx, company.id, address).await?;
    }
    db::companies::record_visit(&mut tx, current.user().id, company.id).await?;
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
                "type_id": company.type_id,
                "status_id": company.status_id,
                "primary_site": address.as_ref().map(|a| &a.name),
            }),
        ),
    )
    .await?;
    let view = detail(&mut tx, company.id, &current).await?;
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

/// Get one company, by id or short id. Counts as opening it: it goes to
/// the top of your recents.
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
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    authorize_in(&current, Action::CompanyRead, id)?;
    let view = detail(&mut tx, id, &current).await?;
    if view.company.archived_at.is_none() {
        db::companies::record_visit(&mut tx, current.user().id, id).await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view))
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
    .with_details(
        body.type_id.map(|t| t.map(CompanyTypeId::from_uuid)),
        body.status_id.map(|s| s.map(CompanyStatusId::from_uuid)),
        body.description.as_deref(),
    )?;
    let address = body
        .primary_site
        .as_ref()
        .map(SiteBody::address)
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
    // An archived type or status stays where it is, but cannot be newly picked.
    db::companies::check_offered(
        &mut tx,
        next.type_id.filter(|t| before.type_id != Some(*t)),
        next.status_id.filter(|s| before.status_id != Some(*s)),
    )
    .await
    .map_err(label_problem)?;
    let mut changes = serde_json::Map::new();
    if next != before {
        let after = db::companies::update(&mut tx, &next)
            .await
            .map_err(label_problem)?;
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
    let view = detail(&mut tx, id, &current).await?;
    tx.commit().await.map_err(ApiError::internal)?;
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
        "type_id",
        serde_json::json!(before.type_id),
        serde_json::json!(after.type_id),
    );
    note(
        "status_id",
        serde_json::json!(before.status_id),
        serde_json::json!(after.status_id),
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
    let view = detail(&mut tx, id, &current).await?;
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
    let view = detail(&mut tx, id, &current).await?;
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

// Favorites and recents.

async fn set_favorite(
    state: &AppState,
    ip: Option<std::net::IpAddr>,
    current: &CurrentSession,
    id: Uuid,
    favorite: bool,
) -> ApiResult<StatusCode> {
    let id = CompanyId::from_uuid(id);
    authorize_in(current, Action::CompanyFavorite, id)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    db::companies::get(&mut *tx, id).await?;
    if db::companies::set_favorite(&mut *tx, current.user().id, id, favorite).await? {
        db::audit::record(
            &mut *tx,
            &audit(
                current,
                ip,
                if favorite {
                    "company.favorite"
                } else {
                    "company.unfavorite"
                },
                id,
                serde_json::json!({}),
            ),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Add a company to your favorites.
#[utoipa::path(
    put,
    path = "/companies/{id}/favorite",
    tag = "companies",
    operation_id = "favoriteCompany",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It is a favorite"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn favorite(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    set_favorite(&state, ip, &current, id, true).await
}

/// Take a company out of your favorites.
#[utoipa::path(
    delete,
    path = "/companies/{id}/favorite",
    tag = "companies",
    operation_id = "unfavoriteCompany",
    params(("id" = Uuid, Path, description = "Company id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It is not a favorite"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn unfavorite(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    set_favorite(&state, ip, &current, id, false).await
}

/// A company in your recents or favorites.
#[derive(Debug, Serialize, ToSchema)]
pub struct ShortcutView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
    #[schema(required = true)]
    pub logo_url: Option<String>,
}

impl From<db::companies::Shortcut> for ShortcutView {
    fn from(s: db::companies::Shortcut) -> Self {
        Self {
            id: s.id.as_uuid(),
            short_id: s.short_id,
            logo_url: s.logo_updated_at.map(|at| logo_url(s.id, at)),
            name: s.name,
        }
    }
}

/// Your recently opened companies and your favorites.
#[derive(Debug, Serialize, ToSchema)]
pub struct Shortcuts {
    /// Newest first.
    pub recents: Vec<ShortcutView>,
    /// By name.
    pub favorites: Vec<ShortcutView>,
}

/// Your recently opened companies, newest first, and your favorites, by
/// name.
#[utoipa::path(
    get,
    path = "/companies/shortcuts",
    tag = "companies",
    operation_id = "companyShortcuts",
    security(("session" = [])),
    responses(
        (status = OK, description = "Recents and favorites", body = Shortcuts),
    )
)]
pub async fn shortcuts(
    State(state): State<AppState>,
    current: CurrentSession,
) -> ApiResult<axum::Json<Shortcuts>> {
    current.authorize(Action::CompanyList, Resource::Instance)?;
    let only = accessible(&current);
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let (recents, favorites) =
        db::companies::shortcuts(&mut conn, current.user().id, only.as_deref()).await?;
    Ok(axum::Json(Shortcuts {
        recents: recents.into_iter().map(ShortcutView::from).collect(),
        favorites: favorites.into_iter().map(ShortcutView::from).collect(),
    }))
}

// Types and statuses.

/// A company type or status still offered, with how many companies
/// (not archived) have it.
#[derive(Debug, Serialize, ToSchema)]
pub struct LabelSummary {
    pub id: Uuid,
    pub name: String,
    pub company_count: i64,
}

impl From<db::companies::Label> for LabelSummary {
    fn from(l: db::companies::Label) -> Self {
        Self {
            id: l.id,
            name: l.name,
            company_count: l.company_count,
        }
    }
}

/// The name of a new company type or status, or a new name for one.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelName {
    pub name: String,
}

/// Records a change to a type or status, such as `company_type.rename`.
async fn record_label_change(
    conn: &mut PgConnection,
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    kind: LabelKind,
    verb: &str,
    id: Uuid,
    detail: serde_json::Value,
) -> ApiResult<()> {
    let resource_type = match kind {
        LabelKind::Type => "company_type",
        LabelKind::Status => "company_status",
    };
    let action = format!("{resource_type}.{verb}");
    db::audit::record(
        conn,
        &db::audit::Entry {
            actor_id: Some(current.user().id),
            company_id: None,
            action: &action,
            resource_type,
            resource_id: Some(id),
            ip,
            detail,
        },
    )
    .await?;
    Ok(())
}

fn label_change_problem(e: db::Error) -> ApiError {
    match e {
        db::Error::Conflict(_) => ApiError::conflict("name_taken", "That name is already in use."),
        db::Error::NotFound => ApiError::not_found("No such type or status."),
        other => other.into(),
    }
}

async fn list_labels(
    state: &AppState,
    current: &CurrentSession,
    kind: LabelKind,
) -> ApiResult<axum::Json<Vec<LabelSummary>>> {
    current.authorize(Action::CompanyList, Resource::Instance)?;
    let labels = db::companies::labels(&state.pool, kind).await?;
    Ok(axum::Json(
        labels.into_iter().map(LabelSummary::from).collect(),
    ))
}

async fn create_label(
    state: &AppState,
    ip: Option<std::net::IpAddr>,
    current: &CurrentSession,
    kind: LabelKind,
    body: &LabelName,
) -> ApiResult<(StatusCode, axum::Json<LabelSummary>)> {
    current.authorize(Action::CompanyLabelCreate, Resource::Instance)?;
    let name = company_label_name(&body.name)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let label = db::companies::create_label(&mut *tx, kind, &name)
        .await
        .map_err(label_change_problem)?;
    record_label_change(
        &mut tx,
        current,
        ip,
        kind,
        "create",
        label.id,
        serde_json::json!({ "name": label.name }),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, axum::Json(label.into())))
}

async fn rename_label(
    state: &AppState,
    ip: Option<std::net::IpAddr>,
    current: &CurrentSession,
    kind: LabelKind,
    id: Uuid,
    body: &LabelName,
) -> ApiResult<axum::Json<LabelSummary>> {
    current.authorize(Action::CompanyLabelManage, Resource::Instance)?;
    let name = company_label_name(&body.name)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let old = db::companies::rename_label(&mut tx, kind, id, &name)
        .await
        .map_err(label_change_problem)?;
    if old != name {
        record_label_change(
            &mut tx,
            current,
            ip,
            kind,
            "rename",
            id,
            serde_json::json!({ "name": { "from": old, "to": name } }),
        )
        .await?;
    }
    let label = db::companies::labels(&mut *tx, kind)
        .await?
        .into_iter()
        .find(|l| l.id == id)
        .ok_or_else(|| ApiError::not_found("No such type or status."))?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(label.into()))
}

async fn archive_label(
    state: &AppState,
    ip: Option<std::net::IpAddr>,
    current: &CurrentSession,
    kind: LabelKind,
    id: Uuid,
) -> ApiResult<StatusCode> {
    current.authorize(Action::CompanyLabelManage, Resource::Instance)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let name = db::companies::archive_label(&mut tx, kind, id)
        .await
        .map_err(label_change_problem)?;
    record_label_change(
        &mut tx,
        current,
        ip,
        kind,
        "archive",
        id,
        serde_json::json!({ "name": name }),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every company type still offered, by name, with how many
/// companies have it.
#[utoipa::path(
    get,
    path = "/company-types",
    tag = "companies",
    operation_id = "listCompanyTypes",
    security(("session" = [])),
    responses((status = OK, description = "The types", body = Vec<LabelSummary>))
)]
pub async fn list_types(
    State(state): State<AppState>,
    current: CurrentSession,
) -> ApiResult<axum::Json<Vec<LabelSummary>>> {
    list_labels(&state, &current, LabelKind::Type).await
}

/// Add a company type.
#[utoipa::path(
    post,
    path = "/company-types",
    tag = "companies",
    operation_id = "createCompanyType",
    request_body = LabelName,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Created", body = LabelSummary),
        (status = CONFLICT, description = "The name is taken",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid name",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create_type(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<LabelName>,
) -> ApiResult<(StatusCode, axum::Json<LabelSummary>)> {
    create_label(&state, ip, &current, LabelKind::Type, &body).await
}

/// Rename a company type. Companies that have it show the new name.
#[utoipa::path(
    patch,
    path = "/company-types/{id}",
    tag = "companies",
    operation_id = "renameCompanyType",
    params(("id" = Uuid, Path, description = "Type id")),
    request_body = LabelName,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Renamed", body = LabelSummary),
        (status = NOT_FOUND, description = "No such type, or it is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The name is taken",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid name",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn rename_type(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<LabelName>,
) -> ApiResult<axum::Json<LabelSummary>> {
    rename_label(&state, ip, &current, LabelKind::Type, id, &body).await
}

/// Archive a company type. It is no longer offered for new choices;
/// companies that have it keep it.
#[utoipa::path(
    post,
    path = "/company-types/{id}/archive",
    tag = "companies",
    operation_id = "archiveCompanyType",
    params(("id" = Uuid, Path, description = "Type id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Archived"),
        (status = NOT_FOUND, description = "No such type, or it is already archived",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn archive_type(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    archive_label(&state, ip, &current, LabelKind::Type, id).await
}

/// Every company status still offered, by name, with how many
/// companies have it.
#[utoipa::path(
    get,
    path = "/company-statuses",
    tag = "companies",
    operation_id = "listCompanyStatuss",
    security(("session" = [])),
    responses((status = OK, description = "The statuses", body = Vec<LabelSummary>))
)]
pub async fn list_statuses(
    State(state): State<AppState>,
    current: CurrentSession,
) -> ApiResult<axum::Json<Vec<LabelSummary>>> {
    list_labels(&state, &current, LabelKind::Status).await
}

/// Add a company status.
#[utoipa::path(
    post,
    path = "/company-statuses",
    tag = "companies",
    operation_id = "createCompanyStatus",
    request_body = LabelName,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Created", body = LabelSummary),
        (status = CONFLICT, description = "The name is taken",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid name",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create_status(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<LabelName>,
) -> ApiResult<(StatusCode, axum::Json<LabelSummary>)> {
    create_label(&state, ip, &current, LabelKind::Status, &body).await
}

/// Rename a company status. Companies that have it show the new name.
#[utoipa::path(
    patch,
    path = "/company-statuses/{id}",
    tag = "companies",
    operation_id = "renameCompanyStatus",
    params(("id" = Uuid, Path, description = "Status id")),
    request_body = LabelName,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Renamed", body = LabelSummary),
        (status = NOT_FOUND, description = "No such status, or it is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The name is taken",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid name",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn rename_status(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<LabelName>,
) -> ApiResult<axum::Json<LabelSummary>> {
    rename_label(&state, ip, &current, LabelKind::Status, id, &body).await
}

/// Archive a company status. It is no longer offered for new choices;
/// companies that have it keep it.
#[utoipa::path(
    post,
    path = "/company-statuses/{id}/archive",
    tag = "companies",
    operation_id = "archiveCompanyStatus",
    params(("id" = Uuid, Path, description = "Status id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Archived"),
        (status = NOT_FOUND, description = "No such status, or it is already archived",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn archive_status(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    archive_label(&state, ip, &current, LabelKind::Status, id).await
}
