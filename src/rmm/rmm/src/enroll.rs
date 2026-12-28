// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Enrolling a device: public, authorized by an enrollment token alone.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use db::enrollment::Refusal;
use http::{ApiError, ApiResult, ClientIp, Problem, agents::agent_url, extract::Json};
use model::{DeviceFacts, OffsetDateTime};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{DeviceTypeView, OsFamilyView},
};

/// What the installer knows about the device.
#[derive(Debug, Deserialize, ToSchema)]
pub struct EnrollFacts {
    pub host_name: String,
    pub os_family: OsFamilyView,
    #[serde(default)]
    pub os_name: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub arch: String,
    pub device_type: DeviceTypeView,
    #[serde(default)]
    pub is_virtual: bool,
    pub last_user: Option<String>,
    /// When the system started, in seconds since 1970.
    pub last_restart: Option<i64>,
}

impl From<EnrollFacts> for DeviceFacts {
    fn from(f: EnrollFacts) -> Self {
        Self {
            host_name: f.host_name,
            os_family: f.os_family.into(),
            os_name: f.os_name,
            os_version: f.os_version,
            arch: f.arch,
            device_type: f.device_type.into(),
            is_virtual: f.is_virtual,
            last_user: f.last_user,
            last_restart: f
                .last_restart
                .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok()),
        }
        .normalize()
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct EnrollDevice {
    /// The enrollment token.
    pub token: String,
    /// The device's Ed25519 public key, base64.
    pub public_key: String,
    /// SHA-256 of the operating system's own identifier, hexadecimal.
    pub machine_id: String,
    pub facts: EnrollFacts,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct EnrolledDevice {
    pub device_id: Uuid,
    /// The address the device's agents should use; null to keep the one the
    /// installer was given.
    #[schema(required = true)]
    pub server_url: Option<String>,
    /// The Ed25519 public key, base64, that signs what the device is told to
    /// do. It does nothing that is not signed with it.
    pub command_key: String,
}

fn key(text: &str) -> Option<[u8; 32]> {
    let bytes: [u8; 32] = STANDARD.decode(text).ok()?.try_into().ok()?;
    signing::PublicKey::from_bytes(&bytes).ok()?;
    Some(bytes)
}

fn hex32(text: &str) -> Option<[u8; 32]> {
    let text = text.as_bytes();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(text.as_chunks::<2>().0) {
        let digit = |c: u8| char::from(c).to_digit(16);
        *byte = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
    }
    Some(out)
}

/// The answer to a refused token or key: which it was, so that the installer
/// can say so.
pub fn refusal(e: Refusal) -> ApiError {
    let refused = |code, detail: &str| ApiError::new(StatusCode::FORBIDDEN, code, detail);
    match e {
        Refusal::UnknownToken => refused("token_invalid", "This enrollment token is not valid."),
        Refusal::Expired => refused(
            "token_expired",
            "This enrollment token has expired. Create a new one with Download Agent.",
        ),
        Refusal::Revoked => refused(
            "token_revoked",
            "This enrollment token was revoked. Create a new one with Download Agent.",
        ),
        Refusal::UsedUp => refused(
            "token_used_up",
            "This enrollment token has been used as often as it may be. \
             Create a new one with Download Agent.",
        ),
        Refusal::KeyRevoked => refused(
            "device_revoked",
            "This device was archived; its old key is no longer accepted.",
        ),
        Refusal::KeyInUse => refused("key_in_use", "This key belongs to another device."),
        Refusal::Db(e) => e.into(),
    }
}

/// Whether a refusal is a guess at a token, rather than a use of a real one.
pub fn is_guess(e: &Refusal) -> bool {
    matches!(e, Refusal::UnknownToken)
}

/// Enroll a device into the token's site. A machine the company already has
/// gets the new key and keeps everything else.
#[utoipa::path(
    post,
    path = "/rmm/enroll",
    tag = "rmm",
    operation_id = "enrollDevice",
    request_body = EnrollDevice,
    responses(
        (status = OK, description = "Enrolled", body = EnrolledDevice),
        (status = FORBIDDEN, description = "The token is not valid (`token_invalid`), has \
            expired (`token_expired`), was revoked (`token_revoked`) or is used up \
            (`token_used_up`), or the key is refused (`device_revoked`, `key_in_use`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many attempts",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn enroll(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<EnrollDevice>,
) -> ApiResult<axum::Json<EnrolledDevice>> {
    rmm.token_failures
        .check(ip)
        .map_err(ApiError::rate_limited)?;
    let public_key = key(&body.public_key)
        .ok_or_else(|| ApiError::validation("public_key: must be an Ed25519 key in base64"))?;
    let machine_id = hex32(&body.machine_id)
        .ok_or_else(|| ApiError::validation("machine_id: must be a SHA-256 in hexadecimal"))?;
    let facts = DeviceFacts::from(body.facts);

    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let site_url = db::settings::branding(&mut *tx).await?.site_url;
    let server_url = agent_url(site_url.as_deref()).map(str::to_owned);
    // Without a site URL, the name the device came by.
    let server_host = server_url
        .as_deref()
        .and_then(signing::host_of)
        .or_else(|| {
            let host = headers.get(header::HOST)?.to_str().ok()?;
            Some(host.to_ascii_lowercase()).filter(|h| (1..=300).contains(&h.len()))
        })
        .ok_or_else(|| ApiError::bad_request("The request names no host."))?;
    let enrolled = db::enrollment::enroll(
        &mut tx,
        &authn::hash_session_token(&body.token),
        &db::enrollment::NewDevice {
            public_key: &public_key,
            machine_id_hash: &machine_id,
            facts: &facts,
            server_host: &server_host,
        },
    )
    .await
    .map_err(|e| {
        if is_guess(&e) {
            rmm.token_failures.failed(ip);
        }
        refusal(e)
    })?;
    let id = enrolled.device_id;
    db::audit::record(
        &mut *tx,
        &db::audit::Entry {
            actor_id: None,
            company_id: Some(enrolled.token.company_id),
            action: if enrolled.is_new {
                "device.enroll"
            } else {
                "device.enroll_again"
            },
            resource_type: "device",
            resource_id: Some(id.as_uuid()),
            ip,
            detail: serde_json::json!({
                "name": facts.host_name,
                "enrollment_token_id": enrolled.token.id,
            }),
        },
    )
    .await?;
    let device = db::devices::get(&mut *tx, id).await?;
    tx.commit().await.map_err(ApiError::internal)?;

    if !enrolled.is_new {
        // Whoever still holds the old key is not this device any more.
        rmm.agents.supersede(id);
    }
    rmm.updated(device);
    Ok(axum::Json(EnrolledDevice {
        device_id: id.as_uuid(),
        server_url,
        command_key: rmm.command_keys.public().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn machine_ids_are_hexadecimal() {
        assert_eq!(hex32(&"0f".repeat(32)), Some([15; 32]));
        assert_eq!(hex32(&"0F".repeat(32)), Some([15; 32]));
        for bad in ["", "0f", &"0g".repeat(32), &"é".repeat(32)] {
            assert_eq!(hex32(bad), None, "{bad}");
        }
    }

    #[test]
    fn keys_are_checked() {
        let good = signing::Key::generate().unwrap().public();
        assert_eq!(key(&good.to_string()), Some(good.to_bytes()));
        assert_eq!(key("AAAA"), None);
        assert_eq!(key("not base64"), None);
    }
}
