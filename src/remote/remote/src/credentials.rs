// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whose credentials are stored on a device to sign in with. The device has
//! them, sealed, and nobody can read them: here they can only be removed.

use authz::Action;
use axum::{extract::State, http::StatusCode};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::Peer,
    devices::{authorize_in, no_such_device, readable},
    extract::Path,
};
use model::{AgentKind, DeviceId, OffsetDateTime, UserId};
use serde::Serialize;
use serde_json::json;
use signing::{Command, Purpose};
use utoipa::ToSchema;
use uuid::Uuid;
use wire::{COMMAND_GOOD_FOR, CredentialsKept, ForgetStored};

use crate::{
    Remote,
    sessions::{RemoteSessionUser, audit, secret},
};

/// A technician's credentials on a device: that they are there, and never what
/// they are.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteCredentials {
    pub user: RemoteSessionUser,
    #[serde(with = "time::serde::rfc3339")]
    pub stored_at: OffsetDateTime,
    /// The device is to forget them, and does so when it is online.
    pub forgetting: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteCredentialsList {
    pub items: Vec<RemoteCredentials>,
}

/// List who has credentials stored on a device.
#[utoipa::path(
    get,
    path = "/remote/devices/{id}/credentials",
    tag = "remote",
    operation_id = "listRemoteCredentials",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "Whose there are", body = RemoteCredentialsList),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(remote): State<Remote>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<RemoteCredentialsList>> {
    let mut conn = remote.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    authorize_in(
        &current,
        Action::RemoteSessionRead,
        device.company_id,
        no_such_device,
    )?;
    // An archived one has forgotten them all.
    let all = if device.archived_at.is_some() {
        Vec::new()
    } else {
        db::remote_credentials::of_device(&mut *conn, device.id).await?
    };
    let items = all.into_iter().map(|c| RemoteCredentials {
        user: RemoteSessionUser {
            id: c.user_id.as_uuid(),
            name: c.user_name,
        },
        stored_at: c.stored_at,
        forgetting: c.forgetting,
    });
    Ok(axum::Json(RemoteCredentialsList {
        items: items.collect(),
    }))
}

/// Have a device forget a user's credentials. One that is offline does so when
/// it is back.
#[utoipa::path(
    delete,
    path = "/remote/devices/{id}/credentials/{user}",
    tag = "remote",
    operation_id = "forgetRemoteCredentials",
    params(
        ("id" = String, Path, description = "Device id or short id"),
        ("user" = Uuid, Path, description = "User id"),
    ),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It forgets them now, or when it is online"),
        (status = FORBIDDEN, description = "Needs devices.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device, or none of this user's on it",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn forget(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path((id, user)): Path<(String, Uuid)>,
) -> ApiResult<StatusCode> {
    let user = UserId::from_uuid(user);
    let mut tx = remote.pool.begin().await.map_err(ApiError::internal)?;
    let device = readable(&mut tx, &current, &id).await?;
    authorize_in(
        &current,
        Action::DeviceUpdate,
        device.company_id,
        no_such_device,
    )?;
    if !db::remote_credentials::forget(&mut *tx, device.id, user).await? {
        return Err(ApiError::not_found(
            "This user has no credentials stored on the device.",
        ));
    }
    let detail = json!({ "name": device.facts.host_name, "of": user });
    let entry = audit(
        Some(current.user().id),
        device.company_id,
        ip,
        "remote.credentials_forget",
        device.id,
        detail,
    );
    db::audit::record(&mut *tx, &entry).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    remote.order_forget(device.id, user)?;
    Ok(StatusCode::NO_CONTENT)
}

impl Remote {
    /// Sends a device the order, if it is online.
    fn order_forget(&self, device: DeviceId, user: UserId) -> ApiResult<()> {
        let Some(expires_at) = self
            .agents
            .until(device, AgentKind::Remote, COMMAND_GOOD_FOR)
        else {
            return Ok(());
        };
        let id = secret().map_err(ApiError::internal)?;
        let user_id = user.to_string();
        let signature = self.command_keys.sign(&Command {
            purpose: Purpose::ForgetCredentials,
            device_id: &device.to_string(),
            id: &id,
            expires_at,
            content: user_id.as_bytes(),
        });
        self.agents.say(
            device,
            AgentKind::Remote,
            ForgetStored {
                id,
                expires_at,
                signature,
                user_id,
            },
        );
        Ok(())
    }

    /// A device's agent has connected: what it was to forget meanwhile.
    pub async fn order_forgotten(&self, peer: Peer) -> Result<(), db::Error> {
        for c in db::remote_credentials::of_device(&self.pool, peer.device).await? {
            if c.forgetting && self.order_forget(peer.device, c.user_id).is_err() {
                tracing::error!("an order cannot be made");
            }
        }
        Ok(())
    }

    /// A device says whose it has.
    pub async fn credentials_kept(
        &self,
        peer: Peer,
        kept: &CredentialsKept,
    ) -> Result<(), db::Error> {
        // No device has more technicians than this.
        let ids = kept.user_ids.iter().take(10_000);
        let users: Vec<_> = ids.filter_map(|id| id.parse().ok()).collect();
        db::remote_credentials::kept(&self.pool, peer.device, &users).await
    }
}
