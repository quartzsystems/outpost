// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The sidebar inside a company: the instance's default layout, and a
//! company's own in its place.

use axum::{extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use authz::{Action, Resource};
use model::{CompanyId, SidebarGroup, SidebarItem, SidebarLayout};

use crate::{
    AppState,
    error::{ApiError, ApiResult, Problem},
    extract::{Json, Path},
    routes::companies::{authorize_in, resolve as resolve_company},
    session::{ClientIp, CurrentSession},
};

/// A page of a company the sidebar can list. Home is always first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidebarPage {
    Devices,
    Sites,
    Alerts,
    Scripts,
    /// Patching / Support.
    Patching,
    Policies,
}

impl From<SidebarItem> for SidebarPage {
    fn from(i: SidebarItem) -> Self {
        match i {
            SidebarItem::Devices => Self::Devices,
            SidebarItem::Sites => Self::Sites,
            SidebarItem::Alerts => Self::Alerts,
            SidebarItem::Scripts => Self::Scripts,
            SidebarItem::Patching => Self::Patching,
            SidebarItem::Policies => Self::Policies,
        }
    }
}

impl From<SidebarPage> for SidebarItem {
    fn from(p: SidebarPage) -> Self {
        match p {
            SidebarPage::Devices => Self::Devices,
            SidebarPage::Sites => Self::Sites,
            SidebarPage::Alerts => Self::Alerts,
            SidebarPage::Scripts => Self::Scripts,
            SidebarPage::Patching => Self::Patching,
            SidebarPage::Policies => Self::Policies,
        }
    }
}

/// A header and the pages under it, in order.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SidebarHeader {
    pub title: String,
    pub items: Vec<SidebarPage>,
}

/// The headers, in order. A page under no header is not listed.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SidebarLayoutView {
    pub groups: Vec<SidebarHeader>,
}

impl From<SidebarLayout> for SidebarLayoutView {
    fn from(l: SidebarLayout) -> Self {
        Self {
            groups: l
                .groups
                .into_iter()
                .map(|g| SidebarHeader {
                    title: g.title,
                    items: g.items.into_iter().map(SidebarPage::from).collect(),
                })
                .collect(),
        }
    }
}

impl TryFrom<SidebarLayoutView> for SidebarLayout {
    type Error = model::ValidationError;

    fn try_from(v: SidebarLayoutView) -> Result<Self, Self::Error> {
        Self::new(
            v.groups
                .into_iter()
                .map(|g| SidebarGroup {
                    title: g.title,
                    items: g.items.into_iter().map(SidebarItem::from).collect(),
                })
                .collect(),
        )
    }
}

/// The sidebar a company shows.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanySidebar {
    pub groups: Vec<SidebarHeader>,
    /// It has a layout of its own; otherwise it shows the default.
    pub customized: bool,
}

/// The layout every company without one of its own shows.
#[utoipa::path(
    get,
    path = "/settings/company-sidebar",
    tag = "settings",
    operation_id = "getDefaultCompanySidebar",
    security(("session" = [])),
    responses(
        (status = OK, description = "The default layout", body = SidebarLayoutView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn default_layout(
    State(state): State<AppState>,
    current: CurrentSession,
) -> ApiResult<axum::Json<SidebarLayoutView>> {
    current.authorize(Action::SettingsRead, Resource::Instance)?;
    Ok(axum::Json(
        db::settings::company_sidebar(&state.pool).await?.into(),
    ))
}

/// Change the layout every company without one of its own shows.
#[utoipa::path(
    put,
    path = "/settings/company-sidebar",
    tag = "settings",
    operation_id = "updateDefaultCompanySidebar",
    request_body = SidebarLayoutView,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The layout as saved", body = SidebarLayoutView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update_default_layout(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SidebarLayoutView>,
) -> ApiResult<axum::Json<SidebarLayoutView>> {
    current.authorize(Action::SettingsUpdate, Resource::Instance)?;
    let after = SidebarLayout::try_from(body)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let before = db::settings::company_sidebar_for_update(&mut *tx).await?;
    if before != after {
        db::settings::set_company_sidebar(&mut *tx, &after).await?;
        db::audit::record(
            &mut *tx,
            &db::audit::Entry {
                actor_id: Some(current.user().id),
                company_id: None,
                action: "settings.update",
                resource_type: "settings",
                resource_id: None,
                ip,
                detail: serde_json::json!({
                    "key": "company_sidebar", "from": before, "to": after,
                }),
            },
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(after.into()))
}

async fn shown(conn: &mut db::PgConnection, company: CompanyId) -> ApiResult<CompanySidebar> {
    let own = db::companies::sidebar(&mut *conn, company).await?;
    let customized = own.is_some();
    let layout = match own {
        Some(l) => l,
        None => db::settings::company_sidebar(&mut *conn).await?,
    };
    Ok(CompanySidebar {
        groups: SidebarLayoutView::from(layout).groups,
        customized,
    })
}

/// The sidebar a company shows: its own layout, or the default.
#[utoipa::path(
    get,
    path = "/companies/{id}/sidebar",
    tag = "companies",
    operation_id = "getCompanySidebar",
    params(("id" = String, Path, description = "Company id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The sidebar", body = CompanySidebar),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn company_layout(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<CompanySidebar>> {
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let company = resolve_company(&mut conn, &id).await?;
    authorize_in(&current, Action::CompanyRead, company)?;
    Ok(axum::Json(shown(&mut conn, company).await?))
}

/// Who manages a company's sidebar: those who manage settings, among
/// the companies they may access.
async fn manageable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<CompanyId> {
    let company = resolve_company(&mut *conn, id).await?;
    authorize_in(current, Action::CompanyRead, company)?;
    current.authorize(Action::SettingsUpdate, Resource::Instance)?;
    Ok(company)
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

/// Give a company a sidebar layout of its own, in place of the default.
#[utoipa::path(
    put,
    path = "/companies/{id}/sidebar",
    tag = "companies",
    operation_id = "updateCompanySidebar",
    params(("id" = String, Path, description = "Company id or short id")),
    request_body = SidebarLayoutView,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The sidebar as saved", body = CompanySidebar),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update_company_layout(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<SidebarLayoutView>,
) -> ApiResult<axum::Json<CompanySidebar>> {
    let after = SidebarLayout::try_from(body)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let company = manageable(&mut tx, &current, &id).await?;
    let before = db::companies::sidebar_for_update(&mut *tx, company).await?;
    if before.as_ref() != Some(&after) {
        db::companies::set_sidebar(&mut *tx, company, Some(&after)).await?;
        db::audit::record(
            &mut *tx,
            &audit(
                &current,
                ip,
                "company.sidebar_update",
                company,
                serde_json::json!({ "from": before, "to": after }),
            ),
        )
        .await?;
    }
    let view = shown(&mut tx, company).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view))
}

/// Put a company back on the default sidebar.
#[utoipa::path(
    delete,
    path = "/companies/{id}/sidebar",
    tag = "companies",
    operation_id = "resetCompanySidebar",
    params(("id" = String, Path, description = "Company id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It shows the default"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn reset_company_layout(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let company = manageable(&mut tx, &current, &id).await?;
    if let Some(before) = db::companies::sidebar_for_update(&mut *tx, company).await? {
        db::companies::set_sidebar(&mut *tx, company, None).await?;
        db::audit::record(
            &mut *tx,
            &audit(
                &current,
                ip,
                "company.sidebar_reset",
                company,
                serde_json::json!({ "from": before }),
            ),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
