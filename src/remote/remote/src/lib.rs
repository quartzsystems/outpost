// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The remote desktop component: everything about seeing and controlling a
//! device from the viewer.
//!
//! It owns the connection of `outpost-remote-agent` and remote sessions:
//! starting them, bringing the viewer and the remote agent together
//! ([`sessions`]), passing on what they say, which it cannot read ([`relay`]),
//! and their history. Its tables are prefixed `remote_`.
//!
//! It never depends on `rmm`, nor `rmm` on it: what both need lives in
//! `core/`, `security/`, `database/` or `server/http`. The `api` crate mounts
//! [`router`] behind its session middleware and [`public_router`] in front of
//! it.

mod credentials;
mod desktop;
mod relay;
mod sessions;

use std::{sync::Arc, time::Duration};

use authz::{Action, Resource};
use axum::{
    Json, Router,
    extract::{FromRef, State, WebSocketUpgrade, ws::rejection::WebSocketUpgradeRejection},
    http::header,
    response::Response,
    routing::get,
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::{Agents, record_command_refused, record_update_problem, short},
    commands::CommandKeys,
    files::AgentFiles,
    rate_limit::FailureLimiter,
};
use model::AgentKind;
use serde::Serialize;
use signing::manifest::{System, file_name};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use wire::agent_message::Body;
use wire::remote::{AWAY_LIMIT, RESTART_LIMIT, TICKET_GOOD_FOR};

/// What the component's handlers share.
#[derive(Clone)]
pub struct Remote {
    pool: db::PgPool,
    agents: Agents,
    files: AgentFiles,
    command_keys: CommandKeys,
    sessions: sessions::Sessions,
    /// Guesses at tickets.
    guesses: Arc<FailureLimiter>,
    limits: Limits,
}

/// How long a session waits for what.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// For the viewer to present its ticket.
    pub ticket: Duration,
    /// For a side that is gone to come back.
    pub away: Duration,
    /// For a device that restarts to come back.
    pub restart: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            ticket: TICKET_GOOD_FOR,
            away: AWAY_LIMIT,
            restart: RESTART_LIMIT,
        }
    }
}

/// Tickets that were not good, from one address in 15 minutes.
const GUESSES: u32 = 30;

impl Remote {
    pub fn new(
        pool: db::PgPool,
        agents: Agents,
        files: AgentFiles,
        command_keys: CommandKeys,
    ) -> Self {
        Self {
            pool,
            agents,
            files,
            command_keys,
            sessions: sessions::Sessions::default(),
            guesses: Arc::new(FailureLimiter::new(GUESSES)),
            limits: Limits::default(),
        }
    }

    /// Other limits, for tests that cannot wait so long.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Ends what a server that stopped left open.
    pub async fn tidy(&self) -> Result<(), db::Error> {
        let outcome = db::remote_sessions::Outcome {
            reason: "the server stopped".to_owned(),
            ..Default::default()
        };
        for id in db::remote_sessions::left_open(&self.pool).await? {
            let found = db::remote_sessions::find(&self.pool, Some(id), None, None).await?;
            for s in found {
                let whose = relay::Whose {
                    id,
                    device: s.device_id,
                    company: s.company_id,
                    user: s.user_id,
                    ip: s.ip.and_then(|ip| ip.parse().ok()),
                };
                whose.over(&self.pool, &outcome).await?;
            }
        }
        Ok(())
    }
}

/// The routes that need a session, for `api` to mount under `/api/v1`.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Remote: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(status))
        .routes(routes!(sessions::create, sessions::list))
        .routes(routes!(sessions::get, sessions::end))
        .routes(routes!(sessions::files))
        .routes(routes!(credentials::list))
        .routes(routes!(desktop::abilities))
        .routes(routes!(credentials::forget))
}

/// The routes devices and viewers use, which have no session: also under
/// `/api/v1`.
pub fn public_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Remote: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(connect))
        .routes(routes!(sessions::connect_viewer))
        .routes(routes!(sessions::connect_device))
}

/// The viewer, to be mounted at the root. Nothing in it is secret.
pub fn downloads<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    Remote: FromRef<S>,
{
    Router::new().route("/download/viewer/windows", get(viewer))
}

async fn viewer(State(remote): State<Remote>) -> ApiResult<Response> {
    let mut response = remote
        .files
        .send(&file_name(sessions::VIEWER, System::Windows))
        .await
        .ok_or_else(|| ApiError::not_found("This server has no viewer to download."))?
        .map_err(ApiError::internal)?;
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        header::HeaderValue::from_static("attachment; filename=\"outpost-viewer.exe\""),
    );
    Ok(response)
}

/// The WebSocket `outpost-remote-agent` keeps open. Binary Protobuf messages,
/// as in `src/protocol/wire/proto/agent.proto`.
#[utoipa::path(
    get,
    path = "/remote/agent",
    tag = "remote",
    operation_id = "connectRemoteAgent",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected; the server speaks first"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many failed attempts",
            body = Problem, content_type = "application/problem+json"),
    )
)]
async fn connect(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    let handler = remote.clone();
    remote
        .agents
        .accept(upgrade, AgentKind::Remote, ip, move |peer, body| {
            let remote = handler.clone();
            async move {
                let done = match body {
                    Body::UpdateProblem(p) => record_update_problem(&remote.pool, peer, &p).await,
                    // It says so whenever it has connected.
                    Body::PolicyApplied(p) => {
                        let applied = remote.agents.policy_applied(peer, &p).await;
                        applied.and(remote.order_forgotten(peer).await)
                    }
                    Body::RemoteDesktop(said) => remote.desktop_said(peer, &said).await,
                    Body::CredentialsKept(kept) => remote.credentials_kept(peer, &kept).await,
                    Body::CommandRefused(refused) => {
                        let reason =
                            format!("the device refused it: {}", short(&refused.reason, 250));
                        remote.sessions.end_where(&reason, |id, open| {
                            id.to_string() == refused.id && open.device == peer.device
                        });
                        record_command_refused(&remote.pool, peer, &refused).await
                    }
                    _ => Ok(()),
                };
                if let Err(e) = done {
                    tracing::error!(
                        device = %peer.device, error = %e, "storing what an agent reported failed"
                    );
                }
            }
        })
}

/// Whether the remote desktop component is running.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteStatus {
    /// Always `remote`.
    pub component: &'static str,
    /// Always `ok`: a component that is not running does not answer.
    pub status: &'static str,
}

/// The state of the remote desktop component.
#[utoipa::path(
    get,
    path = "/remote/status",
    tag = "remote",
    operation_id = "remoteStatus",
    security(("session" = [])),
    responses(
        (status = OK, description = "The component is running", body = RemoteStatus),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "The user may not use administration",
            body = Problem, content_type = "application/problem+json"),
    )
)]
async fn status(current: CurrentSession) -> ApiResult<Json<RemoteStatus>> {
    current.authorize(Action::AdminAccess, Resource::Instance)?;
    Ok(Json(RemoteStatus {
        component: "remote",
        status: "ok",
    }))
}
