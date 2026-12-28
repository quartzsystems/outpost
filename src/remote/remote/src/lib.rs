// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The remote desktop component: everything about seeing and controlling a
//! device from the viewer.
//!
//! It owns the connection of `outpost-remote-agent`, which so far proves who
//! it is and says whether its policy allows Remote Access. It will own remote sessions: starting them, bringing the viewer and the
//! remote agent together, relaying between them, and their history. Its tables
//! are prefixed `remote_`.
//!
//! It never depends on `rmm`, nor `rmm` on it: what both need lives in
//! `core/`, `security/`, `database/` or `server/http`. The `api` crate mounts
//! [`router`] behind its session middleware and [`public_router`] in front of
//! it.

use authz::{Action, Resource};
use axum::{
    Json,
    extract::{FromRef, State, WebSocketUpgrade, ws::rejection::WebSocketUpgradeRejection},
    response::Response,
};
use http::{
    ApiResult, ClientIp, CurrentSession, Problem,
    agents::{Agents, record_update_problem},
};
use model::AgentKind;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use wire::agent_message::Body;

/// What the component's handlers share.
#[derive(Clone)]
pub struct Remote {
    pool: db::PgPool,
    agents: Agents,
}

impl Remote {
    pub fn new(pool: db::PgPool, agents: Agents) -> Self {
        Self { pool, agents }
    }
}

/// The routes that need a session, for `api` to mount under `/api/v1`.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Remote: FromRef<S>,
{
    OpenApiRouter::new().routes(routes!(status))
}

/// The routes devices use, which have no session: also under `/api/v1`.
pub fn public_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Remote: FromRef<S>,
{
    OpenApiRouter::new().routes(routes!(connect))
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
                    Body::PolicyApplied(p) => remote.agents.policy_applied(peer, &p).await,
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
