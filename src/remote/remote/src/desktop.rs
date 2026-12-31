// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a device's screen can be used for, as its agent says.

use std::sync::Arc;

use axum::extract::State;
use db::remote_desktops::Ability;
use http::{
    ApiError, ApiResult, CurrentSession, Problem,
    agents::{DeviceChange, DeviceEvent, Peer, short},
    devices::readable,
    extract::Path,
};
use model::{RemoteDesktop, RemoteDesktopState, RemotePermission};
use serde::Serialize;
use utoipa::ToSchema;
use wire::{
    RemoteDesktop as Said,
    remote::Can,
    remote_desktop::{Permission, State as SaidState},
};

use crate::Remote;

/// The longest reason that is kept, in characters.
const LONGEST_REASON: usize = 300;

/// Something a viewer can ask of a device.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteAbility {
    /// `control`, `secure_attention`, `lock_screen`, `type_clipboard`,
    /// `restart`, `safe_mode`, `store_credentials`, `send_credentials`,
    /// `block_input`, `blank_screens`, `stay_awake`, `share_clipboard`,
    /// `clipboard_pictures`, `print`, `sound`, `logon_sessions`, `files`,
    /// `drop_targets`, `show_screen`, `screenshots`, `h264` or
    /// `ask_permission`.
    pub can: String,
    /// Why the device cannot do it; null if it can.
    #[schema(required = true)]
    pub unavailable: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteAbilities {
    pub items: Vec<RemoteAbility>,
}

/// List what a device can do in a remote desktop session. Empty while its
/// agent has not said it, which older ones never do.
#[utoipa::path(
    get,
    path = "/remote/devices/{id}/abilities",
    tag = "remote",
    operation_id = "listRemoteAbilities",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "What it can do, and what not", body = RemoteAbilities),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn abilities(
    State(remote): State<Remote>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<RemoteAbilities>> {
    let mut conn = remote.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let all = db::remote_desktops::abilities(&mut *conn, device.id).await?;
    let items = all.into_iter().map(|a| RemoteAbility {
        can: a.can,
        unavailable: Some(a.unavailable).filter(|why| !why.is_empty()),
    });
    Ok(axum::Json(RemoteAbilities {
        items: items.collect(),
    }))
}

/// What is kept of what a device said; `None` if it is newer than this server.
fn understood(said: &Said) -> Option<(RemoteDesktop, Vec<Ability>)> {
    let state = match said.state() {
        SaidState::Unspecified => return None,
        SaidState::Ready => RemoteDesktopState::Ready,
        SaidState::NoDesktop => RemoteDesktopState::NoDesktop,
        SaidState::NeedsPermission => RemoteDesktopState::NeedsPermission,
        SaidState::NeedsConsent => RemoteDesktopState::NeedsConsent,
        SaidState::NotPossible => RemoteDesktopState::NotPossible,
        SaidState::NotAvailable => RemoteDesktopState::NotAvailable,
    };
    let missing = [
        (
            Permission::ScreenRecording,
            RemotePermission::ScreenRecording,
        ),
        (Permission::Accessibility, RemotePermission::Accessibility),
    ];
    let missing = missing
        .into_iter()
        .filter(|(p, _)| said.missing().any(|m| m == *p));
    let name = |can: Can| can.as_str_name().trim_start_matches("CAN_").to_lowercase();
    // Each once, whatever is said.
    let abilities = Can::ALL.into_iter().filter_map(|can| {
        let found = said.abilities.iter().find(|a| a.can() == can)?;
        Some(Ability {
            can: name(can),
            unavailable: short(&found.unavailable, LONGEST_REASON),
        })
    });
    let desktop = RemoteDesktop {
        state,
        missing: missing.map(|(_, kept)| kept).collect(),
        reason: short(&said.reason, LONGEST_REASON),
    };
    Some((desktop, abilities.collect()))
}

impl Remote {
    /// A device says whether its screen can be shown, and what it can do.
    pub async fn desktop_said(&self, peer: Peer, said: &Said) -> Result<(), db::Error> {
        let Some((desktop, abilities)) = understood(said) else {
            return Ok(());
        };
        if db::remote_desktops::set(&self.pool, peer.device, &desktop, &abilities).await? {
            let device = db::devices::get(&self.pool, peer.device).await?;
            self.agents.publish(DeviceEvent {
                company_id: device.company_id,
                device_id: device.id,
                change: DeviceChange::Updated(Arc::new(device)),
            });
        }
        Ok(())
    }
}
