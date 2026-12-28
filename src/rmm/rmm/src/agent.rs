// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The connection of `outpost-agent`, and what it reports.

use axum::{
    extract::{State, WebSocketUpgrade, ws::rejection::WebSocketUpgradeRejection},
    response::Response,
};
use http::{ApiResult, ClientIp, Problem};
use model::{AgentKind, CompanyId, DeviceFacts, DeviceId, DeviceType, OffsetDateTime, OsFamily};
use wire::agent_message::Body;

use crate::Rmm;

/// The WebSocket `outpost-agent` keeps open. Binary Protobuf messages, as in
/// `src/protocol/wire/proto/agent.proto`.
#[utoipa::path(
    get,
    path = "/rmm/agent",
    tag = "rmm",
    operation_id = "connectAgent",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected; the server speaks first"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many failed attempts",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn connect(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    let handler = rmm.clone();
    rmm.agents
        .accept(upgrade, AgentKind::Rmm, ip, move |device, company, body| {
            let rmm = handler.clone();
            async move {
                if let Err(e) = rmm.heard(device, company, body).await {
                    tracing::error!(%device, error = %e, "storing what an agent reported failed");
                }
            }
        })
}

fn facts(f: wire::Facts) -> Option<DeviceFacts> {
    let os_family = match f.os_family() {
        wire::OsFamily::Windows => OsFamily::Windows,
        wire::OsFamily::Macos => OsFamily::Macos,
        wire::OsFamily::Linux => OsFamily::Linux,
        wire::OsFamily::Unspecified => return None,
    };
    let device_type = match f.device_type() {
        wire::DeviceType::Desktop => DeviceType::Desktop,
        wire::DeviceType::Server => DeviceType::Server,
        wire::DeviceType::Unspecified => return None,
    };
    Some(
        DeviceFacts {
            host_name: f.host_name,
            os_family,
            os_name: f.os_name,
            os_version: f.os_version,
            arch: f.arch,
            device_type,
            is_virtual: f.is_virtual,
            last_user: Some(f.last_user),
            last_restart: (f.last_restart > 0)
                .then(|| OffsetDateTime::from_unix_timestamp(f.last_restart).ok())
                .flatten(),
        }
        .normalize(),
    )
}

impl Rmm {
    async fn heard(
        &self,
        device: DeviceId,
        company: CompanyId,
        body: Body,
    ) -> Result<(), db::Error> {
        match body {
            Body::Facts(f) => {
                if let Some(f) = facts(f)
                    && db::devices::set_facts(&self.pool, device, &f).await?
                {
                    self.updated(db::devices::get(&self.pool, device).await?);
                }
                Ok(())
            }
            Body::UpdateProblem(p) => {
                http::agents::record_update_problem(&self.pool, AgentKind::Rmm, device, company, &p)
                    .await
            }
            Body::Hello(_)
            | Body::Heartbeat(_)
            | Body::PolicyApplied(_)
            | Body::Records(_)
            | Body::LiveSamples(_)
            | Body::InventoryHash(_)
            | Body::InventoryPart(_) => Ok(()),
        }
    }
}
