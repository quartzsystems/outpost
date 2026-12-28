// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Enrollment tokens: list, create, revoke.

use authz::{Action, Resource};
use axum::{extract::State, http::StatusCode};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::agent_url,
    extract::{Json, Path, Query},
};
use model::{
    CompanyId, EnrollmentToken, EnrollmentTokenId, NewEnrollmentToken, OffsetDateTime, SiteId,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{DeviceSite, OsFamilyView, authorize_in},
};

/// An enrollment token. The token itself is shown only when it is created.
#[derive(Debug, Serialize, ToSchema)]
pub struct EnrollmentTokenView {
    pub id: Uuid,
    pub name: String,
    pub company_id: Uuid,
    pub company_name: String,
    pub site: DeviceSite,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// Null: any number of uses.
    #[schema(required = true)]
    pub max_uses: Option<i32>,
    pub uses: i32,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl From<EnrollmentToken> for EnrollmentTokenView {
    fn from(t: EnrollmentToken) -> Self {
        Self {
            id: t.id.as_uuid(),
            name: t.name,
            company_id: t.company_id.as_uuid(),
            company_name: t.company_name,
            site: DeviceSite {
                id: t.site_id.as_uuid(),
                name: t.site_name,
            },
            expires_at: t.expires_at,
            max_uses: t.max_uses,
            uses: t.uses,
            created_at: t.created_at,
        }
    }
}

/// How to install the agents on one operating system.
#[derive(Debug, Serialize, ToSchema)]
pub struct Installer {
    pub system: OsFamilyView,
    /// Where to download the installer to run by hand.
    pub download_url: String,
    /// One line to paste into a terminal: installs without asking.
    pub command: String,
}

/// A new enrollment token, with everything made from it. None of it can be
/// shown again.
#[derive(Debug, Serialize, ToSchema)]
pub struct CreatedEnrollmentToken {
    pub token: EnrollmentTokenView,
    /// Windows, macOS, Linux.
    pub installers: Vec<Installer>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateEnrollmentToken {
    pub company_id: Uuid,
    /// Devices enroll into this site.
    pub site_id: Uuid,
    pub name: Option<String>,
    /// 1 to 365 (default 7).
    pub expires_in_days: Option<u16>,
    /// Omit for any number of uses.
    pub max_uses: Option<i32>,
}

fn installers(url: &str, token: &str) -> Vec<Installer> {
    [
        OsFamilyView::Windows,
        OsFamilyView::Macos,
        OsFamilyView::Linux,
    ]
    .into_iter()
    .map(|system| {
        let (name, command) = match system {
            OsFamilyView::Windows => (
                "windows",
                format!(
                    "powershell -ExecutionPolicy Bypass -Command \
                     \"irm '{url}/install/windows.ps1?token={token}' | iex\""
                ),
            ),
            OsFamilyView::Macos | OsFamilyView::Linux => (
                if system == OsFamilyView::Macos {
                    "macos"
                } else {
                    "linux"
                },
                format!("curl -fsSL '{url}/install/unix.sh?token={token}' | sudo sh"),
            ),
        };
        Installer {
            system,
            download_url: format!("{url}/download/outpost-setup/{name}?token={token}"),
            command,
        }
    })
    .collect()
}

fn audit<'a>(
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    action: &'a str,
    token: &EnrollmentToken,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: Some(token.company_id),
        action,
        resource_type: "enrollment_token",
        resource_id: Some(token.id.as_uuid()),
        ip,
        detail: serde_json::json!({
            "name": token.name,
            "site": token.site_name,
            "expires_at": token.expires_at.unix_timestamp(),
            "max_uses": token.max_uses,
            "uses": token.uses,
        }),
    }
}

/// List the enrollment tokens you may manage, newest first. Revoked ones, and
/// ones that expired over a month ago, are left out.
#[utoipa::path(
    get,
    path = "/rmm/enrollment-tokens",
    tag = "rmm",
    operation_id = "listEnrollmentTokens",
    security(("session" = [])),
    responses(
        (status = OK, description = "The tokens", body = Vec<EnrollmentTokenView>),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<Vec<EnrollmentTokenView>>> {
    current.authorize(Action::EnrollmentTokenList, Resource::Instance)?;
    let tokens = db::enrollment::list(&rmm.pool, current.companies().as_deref()).await?;
    Ok(axum::Json(tokens.into_iter().map(Into::into).collect()))
}

/// Create an enrollment token for one site. Refused with `site_url_required`
/// until the instance has an https:// site URL: installers carry it.
#[utoipa::path(
    post,
    path = "/rmm/enrollment-tokens",
    tag = "rmm",
    operation_id = "createEnrollmentToken",
    request_body = CreateEnrollmentToken,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Created", body = CreatedEnrollmentToken),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "The site URL is not set, or not an https:// one",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<CreateEnrollmentToken>,
) -> ApiResult<(StatusCode, axum::Json<CreatedEnrollmentToken>)> {
    let company = CompanyId::from_uuid(body.company_id);
    authorize_in(&current, Action::EnrollmentTokenCreate, company, || {
        ApiError::not_found("No such company.")
    })?;
    let new = NewEnrollmentToken::new(body.name.as_deref(), body.expires_in_days, body.max_uses)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let site_url = db::settings::branding(&mut *tx).await?.site_url;
    let url = agent_url(site_url.as_deref()).ok_or_else(|| {
        ApiError::conflict(
            "site_url_required",
            "Set the site URL to an https:// address without a path first \
             (Settings, General, Branding): agents connect to it.",
        )
    })?;
    // 32 random bytes, stored only as their SHA-256, like a session's.
    let secret = authn::SessionToken::generate().map_err(ApiError::internal)?;
    let token = db::enrollment::create(
        &mut tx,
        company,
        SiteId::from_uuid(body.site_id),
        &new,
        &secret.hash,
        current.user().id,
    )
    .await
    .map_err(|e| match e {
        db::Error::Invalid(_) => ApiError::validation("site_id: must be a site of the company"),
        other => other.into(),
    })?;
    db::audit::record(
        &mut *tx,
        &audit(&current, ip, "enrollment_token.create", &token),
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((
        StatusCode::CREATED,
        axum::Json(CreatedEnrollmentToken {
            installers: installers(url, &secret.secret),
            token: token.into(),
        }),
    ))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RevokeParams {
    /// Leave the token alone if a device has used it (default false).
    pub if_unused: Option<bool>,
}

/// Revoke an enrollment token. Devices it enrolled stay.
#[utoipa::path(
    delete,
    path = "/rmm/enrollment-tokens/{id}",
    tag = "rmm",
    operation_id = "revokeEnrollmentToken",
    params(("id" = Uuid, Path, description = "Token id"), RevokeParams),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Revoked, or left alone as asked"),
        (status = FORBIDDEN, description = "Not allowed",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such token",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn revoke(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Query(params): Query<RevokeParams>,
) -> ApiResult<StatusCode> {
    let missing = || ApiError::not_found("No such enrollment token.");
    let id = EnrollmentTokenId::from_uuid(id);
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let token = db::enrollment::get(&mut *tx, id)
        .await
        .map_err(|e| match e {
            db::Error::NotFound => missing(),
            other => other.into(),
        })?;
    authorize_in(
        &current,
        Action::EnrollmentTokenRevoke,
        token.company_id,
        missing,
    )?;
    if db::enrollment::revoke(&mut *tx, id, params.if_unused.unwrap_or(false)).await? {
        db::audit::record(
            &mut *tx,
            &audit(&current, ip, "enrollment_token.revoke", &token),
        )
        .await?;
    }
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
