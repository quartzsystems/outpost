// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Removing Outpost from devices. An order waits in the database until its
//! device connects; the device says that it is ready, the server archives it,
//! and with that the device starts its uninstaller.

use authz::Action;
use axum::extract::State;
use db::jobs::Candidate;
use http::{ApiError, ApiResult, ClientIp, CurrentSession, Problem, agents::Peer, extract::Json};
use model::{AgentKind, DeviceId, UninstallId};
use serde::{Deserialize, Serialize};
use serde_json::json;
use signing::{Command, Purpose};
use utoipa::ToSchema;
use uuid::Uuid;
use wire::uninstall_state::Kind;

use crate::{Rmm, metrics::clean_to, patch_jobs::devices_for};

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UninstallDevices {
    /// 1 to 10,000.
    pub device_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UninstallSummary {
    /// On how many devices this changed something.
    pub devices: usize,
}

/// Remove Outpost from devices: both agents, and all they brought. Each is
/// archived when it says that it starts; one that is offline is waited for
/// however long it takes. Where an order waits already, nothing changes.
#[utoipa::path(
    post,
    path = "/rmm/devices/uninstall",
    tag = "rmm",
    operation_id = "uninstallDevices",
    request_body = UninstallDevices,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Ordered", body = UninstallSummary),
        (status = FORBIDDEN, description = "Needs devices.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn order(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<UninstallDevices>,
) -> ApiResult<axum::Json<UninstallSummary>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let devices = devices_for(&mut tx, &current, Action::DeviceUninstall, body.device_ids).await?;
    let ids: Vec<DeviceId> = devices.iter().map(|d| d.device).collect();
    db::uninstalls::forget_failed(&mut *tx, &ids).await?;
    let ordered = db::uninstalls::order(&mut *tx, &ids, current.user().id).await?;
    note(
        &mut tx,
        &current,
        ip,
        "device.uninstall",
        &devices,
        &ordered,
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    // It is ordered whatever comes now: a device that connects asks again.
    if let Err(e) = rmm.send_uninstalls(&ordered).await {
        tracing::warn!(error = %e, "sending orders to uninstall failed");
    }
    rmm.devices_changed(&ordered).await?;
    Ok(axum::Json(UninstallSummary {
        devices: ordered.len(),
    }))
}

/// Take back orders to remove Outpost that devices have not started on, and
/// clear those that failed.
#[utoipa::path(
    post,
    path = "/rmm/devices/uninstall/cancel",
    tag = "rmm",
    operation_id = "cancelUninstallDevices",
    request_body = UninstallDevices,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Taken back", body = UninstallSummary),
        (status = FORBIDDEN, description = "Needs devices.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device, or it has started",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn cancel(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<UninstallDevices>,
) -> ApiResult<axum::Json<UninstallSummary>> {
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let devices = devices_for(&mut tx, &current, Action::DeviceUninstall, body.device_ids).await?;
    let ids: Vec<DeviceId> = devices.iter().map(|d| d.device).collect();
    let cancelled = db::uninstalls::cancel(&mut *tx, &ids).await?;
    let changed: Vec<DeviceId> = cancelled.iter().map(|c| c.device).collect();
    note(
        &mut tx,
        &current,
        ip,
        "device.uninstall_cancel",
        &devices,
        &changed,
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    for c in cancelled.iter().filter(|c| c.waited) {
        rmm.never_mind(c.device, &c.id.to_string());
    }
    rmm.devices_changed(&changed).await?;
    Ok(axum::Json(UninstallSummary {
        devices: changed.len(),
    }))
}

/// One line in the audit log for each of `changed`.
async fn note(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    ip: Option<std::net::IpAddr>,
    action: &str,
    devices: &[Candidate],
    changed: &[DeviceId],
) -> Result<(), db::Error> {
    let changed: std::collections::HashSet<_> = changed.iter().collect();
    for d in devices.iter().filter(|d| changed.contains(&d.device)) {
        let entry = db::audit::Entry {
            actor_id: Some(current.user().id),
            company_id: Some(d.company),
            action,
            resource_type: "device",
            resource_id: Some(d.device.as_uuid()),
            ip,
            detail: json!({ "friendly_name": d.name }),
        };
        db::audit::record(&mut *conn, &entry).await?;
    }
    Ok(())
}

impl Rmm {
    /// Sends these devices what waits for them, signed anew. Those that are
    /// offline get it when they connect, and so do those whose agent is too
    /// old to know it, which then has updated itself.
    pub(crate) async fn send_uninstalls(&self, devices: &[DeviceId]) -> Result<(), db::Error> {
        let key = self.command_keys.public().to_bytes();
        for order in db::uninstalls::waiting(&self.pool, &key, devices).await? {
            let Some(expires_at) =
                self.agents
                    .until(order.device, AgentKind::Rmm, wire::COMMAND_GOOD_FOR)
            else {
                continue;
            };
            let order_id = order.id.to_string();
            let signature = self.command_keys.sign(&Command {
                purpose: Purpose::Uninstall,
                device_id: &order.device.to_string(),
                id: &order_id,
                expires_at,
                content: &[],
            });
            let message = wire::Uninstall {
                order_id,
                expires_at,
                signature: signature.to_vec(),
            };
            self.agents.say(order.device, AgentKind::Rmm, message);
        }
        Ok(())
    }

    fn never_mind(&self, device: DeviceId, order: &str) {
        let message = wire::CancelUninstall {
            order_id: order.to_owned(),
        };
        self.agents.say(device, AgentKind::Rmm, message);
    }

    /// A device answered an order.
    pub(crate) async fn uninstall_state(
        &self,
        peer: Peer,
        state: &wire::UninstallState,
    ) -> Result<(), db::Error> {
        let Ok(id) = state.order_id.parse::<UninstallId>() else {
            return Ok(());
        };
        match state.kind() {
            Kind::Starting => self.uninstall_starts(peer.device, id).await,
            Kind::Failed => {
                let reason = clean_to(&state.reason, 500);
                self.uninstall_failed(peer.device, id, &reason).await
            }
            Kind::Unspecified => Ok(()),
        }
    }

    /// Archives the device, which is what it waits for.
    async fn uninstall_starts(&self, id: DeviceId, order: UninstallId) -> Result<(), db::Error> {
        let mut tx = self.pool.begin().await?;
        let device = db::devices::get_for_update(&mut tx, id).await?;
        let ordered = if device.archived_at.is_none() {
            db::uninstalls::started(&mut *tx, id, order).await?
        } else {
            None
        };
        let Some(ordered) = ordered else {
            // Taken back in the meantime.
            self.never_mind(id, &order.to_string());
            return Ok(());
        };
        let reason = format!("Uninstalled by {}", ordered.user_name);
        let entry = db::audit::Entry {
            actor_id: Some(ordered.by),
            company_id: Some(device.company_id),
            action: "device.archive",
            resource_type: "device",
            resource_id: Some(id.as_uuid()),
            ip: None,
            detail: json!({
                "name": device.facts.host_name,
                "friendly_name": device.friendly_name,
                "reason": reason,
            }),
        };
        let archived = self
            .archive(&mut tx, &device, Some(&reason), &entry)
            .await?;
        tx.commit().await?;
        self.archived(archived).await
    }

    pub(crate) async fn uninstall_failed(
        &self,
        device: DeviceId,
        order: UninstallId,
        reason: &str,
    ) -> Result<(), db::Error> {
        let reason = if reason.is_empty() {
            "the device did not say why"
        } else {
            reason
        };
        if db::uninstalls::failed(&self.pool, device, order, reason).await? {
            self.devices_changed(&[device]).await?;
        }
        Ok(())
    }
}
