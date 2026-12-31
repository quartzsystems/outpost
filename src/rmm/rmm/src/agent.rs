// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The connection of `outpost-agent`, and what it reports.

use axum::{
    extract::{State, WebSocketUpgrade, ws::rejection::WebSocketUpgradeRejection},
    response::Response,
};
use http::{ApiResult, ClientIp, Problem, agents::Peer};
use model::{AgentKind, DeviceFacts, DeviceType, OffsetDateTime, OsFamily};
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
        .accept(upgrade, AgentKind::Rmm, ip, move |peer, body| {
            let rmm = handler.clone();
            async move {
                if let Err(e) = rmm.heard(peer, body).await {
                    tracing::error!(device = %peer.device, error = %e, "storing what an agent reported failed");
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
        wire::DeviceType::Hypervisor => DeviceType::Hypervisor,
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
    async fn heard(&self, peer: Peer, body: Body) -> Result<(), db::Error> {
        match body {
            Body::Facts(f) => {
                if let Some(f) = facts(f)
                    && db::devices::set_facts(&self.pool, peer.device, &f).await?
                {
                    self.updated(db::devices::get(&self.pool, peer.device).await?);
                    if f.device_type != DeviceType::Hypervisor {
                        self.no_hypervisor(peer).await?;
                    }
                }
                Ok(())
            }
            Body::UpdateProblem(p) => {
                http::agents::record_update_problem(&self.pool, peer, &p).await
            }
            Body::PolicyApplied(p) => self.agents.policy_applied(peer, &p).await,
            Body::Records(r) => {
                match r.queue() {
                    wire::Queue::Minutes => self.take_minutes(peer, r),
                    wire::Queue::Alerts => self.take_alerts(peer, r).await?,
                    wire::Queue::Runs => self.take_runs(peer, r).await,
                    wire::Queue::Installs => self.take_installs(peer, r).await,
                    wire::Queue::Unspecified => {}
                }
                Ok(())
            }
            Body::LiveSamples(l) => {
                self.live_samples(peer, l.samples);
                Ok(())
            }
            Body::InventoryHash(h) => self.inventory_hash(peer, &h).await,
            Body::InventoryPart(p) => self.inventory_part(peer, p).await,
            Body::GuestsPart(p) => self.guests_part(peer, p).await,
            Body::CommandKeyTrusted(t) => self.command_key_trusted(peer, &t.public_key).await,
            Body::CommandRefused(r) => self.command_refused(peer, &r).await,
            Body::CommunicatorState(s) => self.communicator_state(peer, &s).await,
            Body::UninstallState(s) => self.uninstall_state(peer, &s).await,
            Body::LiveOutput(o) => {
                self.live_output(peer, o);
                Ok(())
            }
            Body::PatchingState(s) => {
                self.patching_state(peer, s).await;
                Ok(())
            }
            Body::UpdateReportHash(h) => self.update_report_hash(peer, &h.sha256).await,
            Body::UpdateReportPart(p) => {
                self.update_report_part(peer, p).await;
                Ok(())
            }
            Body::TerminalTicket(_)
            | Body::RemoteTicket(_)
            | Body::TerminalData(_)
            | Body::TerminalEnd(_)
            | Body::Hello(_)
            | Body::CredentialsKept(_)
            | Body::RemoteDesktop(_)
            | Body::Heartbeat(_) => Ok(()),
        }
    }
}
