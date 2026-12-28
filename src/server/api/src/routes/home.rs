// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A company's home page: its Quick Notes, its sites and
//! its activity feed.

use axum::extract::State;
use model::{CompanyId, OffsetDateTime};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use authz::{Action, Resource};

use crate::{
    AppState,
    error::{ApiError, ApiResult, Problem},
    extract::{Json, Path, Query},
    routes::companies::{authorize_in, resolve},
    session::{ClientIp, CurrentSession},
    views::avatar_url,
};

/// How many sites the page lists.
const SITES_LIMIT: i64 = 5;
const ACTIVITY_DEFAULT: u32 = 20;
const ACTIVITY_MAX: u32 = 100;

/// A site, for the home page's list.
#[derive(Debug, Serialize, ToSchema)]
pub struct HomeSite {
    pub id: Uuid,
    pub name: String,
}

/// A company's home page.
#[derive(Debug, Serialize, ToSchema)]
pub struct CompanyHome {
    /// What everyone working for it should know first, in Markdown.
    pub quick_notes: String,
    /// Whether you may change the Quick Notes.
    pub can_edit_quick_notes: bool,
    /// The primary site first, then by name.
    pub sites: Vec<HomeSite>,
}

/// A company's home page: Quick Notes and sites.
#[utoipa::path(
    get,
    path = "/companies/{id}/home",
    tag = "companies",
    operation_id = "getCompanyHome",
    params(("id" = String, Path, description = "Company id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The home page", body = CompanyHome),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<CompanyHome>> {
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let company = resolve(&mut conn, &id).await?;
    authorize_in(&current, Action::CompanyRead, company)?;
    let archived = db::companies::get(&mut *conn, company).await?.is_archived();
    let can_edit_quick_notes = !archived
        && current
            .authorize(Action::CompanyUpdate, Resource::Company(company))
            .is_ok();
    Ok(axum::Json(CompanyHome {
        quick_notes: db::home::quick_notes(&mut *conn, company).await?,
        can_edit_quick_notes,
        sites: db::home::sites(&mut *conn, company, SITES_LIMIT)
            .await?
            .into_iter()
            .map(|(id, name)| HomeSite { id, name })
            .collect(),
    }))
}

/// New Quick Notes.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QuickNotesBody {
    /// Markdown, at most 20,000 characters; empty to have none.
    pub quick_notes: String,
}

/// Replace a company's Quick Notes.
#[utoipa::path(
    put,
    path = "/companies/{id}/quick-notes",
    tag = "companies",
    operation_id = "setQuickNotes",
    params(("id" = Uuid, Path, description = "Company id")),
    request_body = QuickNotesBody,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Saved", body = QuickNotesBody),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The company is archived",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Too long",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn set_quick_notes(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<QuickNotesBody>,
) -> ApiResult<axum::Json<QuickNotesBody>> {
    let company = CompanyId::from_uuid(id);
    authorize_in(&current, Action::CompanyUpdate, company)?;
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    if db::companies::get_for_update(&mut *tx, company)
        .await?
        .is_archived()
    {
        return Err(ApiError::conflict(
            "archived",
            "The company is archived; its Quick Notes cannot be changed.",
        ));
    }
    let changed = db::home::set_quick_notes(&mut *tx, company, &body.quick_notes)
        .await
        .map_err(|e| match e {
            db::Error::Invalid(what) => ApiError::validation(format!("quick_notes: {what}.")),
            other => other.into(),
        })?;
    if changed {
        db::audit::record(
            &mut *tx,
            &db::audit::Entry {
                actor_id: Some(current.user().id),
                company_id: Some(company),
                action: "company.quick_notes_update",
                resource_type: "company",
                resource_id: Some(company.as_uuid()),
                ip,
                detail: serde_json::json!({}),
            },
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(body))
}

/// How many of the latest changes to list.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ActivityParams {
    /// 1 to 100; 20 by default.
    pub limit: Option<u32>,
}

/// Who changed something, and what.
#[derive(Debug, Serialize, ToSchema)]
pub struct ActivityEntry {
    pub id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The audit action, such as `company.update`.
    pub action: String,
    /// The actor's name, or their email without one; null if they are gone.
    #[schema(required = true)]
    pub actor_name: Option<String>,
    #[schema(required = true)]
    pub actor_avatar_url: Option<String>,
}

/// A company's latest changes, newest first.
#[utoipa::path(
    get,
    path = "/companies/{id}/activity",
    tag = "companies",
    operation_id = "companyActivity",
    params(("id" = String, Path, description = "Company id or short id"), ActivityParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "The latest changes", body = Vec<ActivityEntry>),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn activity(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    Query(params): Query<ActivityParams>,
) -> ApiResult<axum::Json<Vec<ActivityEntry>>> {
    let limit = params.limit.unwrap_or(ACTIVITY_DEFAULT);
    if !(1..=ACTIVITY_MAX).contains(&limit) {
        return Err(ApiError::bad_request("limit is 1 to 100."));
    }
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    let company = resolve(&mut conn, &id).await?;
    authorize_in(&current, Action::CompanyRead, company)?;
    let rows = db::home::activity(&mut *conn, company, i64::from(limit)).await?;
    Ok(axum::Json(
        rows.into_iter()
            .map(|a| ActivityEntry {
                id: a.id,
                at: a.at,
                action: a.action,
                actor_name: a.actor_name,
                actor_avatar_url: match (a.actor_id, a.actor_avatar_updated_at) {
                    (Some(user), Some(at)) => Some(avatar_url(user, at)),
                    _ => None,
                },
            })
            .collect(),
    ))
}
