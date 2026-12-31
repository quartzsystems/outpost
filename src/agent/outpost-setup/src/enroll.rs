// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Making the device known to the server.

use link::{Identity, http};
use serde::Deserialize;
use serde_json::json;
use signing::{Key, PublicKey};
use wire::{DeviceType, OsFamily};

use crate::{Doing, Failure};

#[derive(Deserialize)]
struct Enrolled {
    device_id: String,
    server_url: Option<String>,
    /// Missing in the answer of a server older than this installer.
    command_key: Option<String>,
}

/// The part of a refusal worth showing.
#[derive(Default, Deserialize)]
struct Problem {
    #[serde(default)]
    detail: String,
}

/// Fails unless there is an Outpost server at `url`.
pub async fn reach(url: &str) -> Result<(), Failure> {
    let answer = http::get(url, "/api/v1/health").await?;
    if !answer.status.is_success() {
        return Err(Failure::new(format!(
            "{url} does not answer as an Outpost server ({})",
            answer.status.as_u16()
        )));
    }
    Ok(())
}

/// Makes a key and enrolls this device with it.
pub async fn enroll(url: &str, token: &str) -> Result<Identity, Failure> {
    let machine_id = facts::machine_id()
        .ok_or_else(|| Failure::new("this system has no identifier (on Linux: /etc/machine-id)"))?;
    let key = Key::generate().doing("making the device's key")?;
    let facts = tokio::task::spawn_blocking(facts::look)
        .await
        .doing("looking at this device")?;
    let body = json!({
        "token": token,
        "public_key": key.public().to_string(),
        "machine_id": machine_id,
        "facts": {
            "os_family": match facts.os_family() {
                OsFamily::Windows => "windows",
                OsFamily::Macos => "macos",
                OsFamily::Linux | OsFamily::Unspecified => "linux",
            },
            "device_type": match facts.device_type() {
                DeviceType::Desktop => "desktop",
                DeviceType::Hypervisor => "hypervisor",
                DeviceType::Server | DeviceType::Unspecified => "server",
            },
            "host_name": facts.host_name,
            "os_name": facts.os_name,
            "os_version": facts.os_version,
            "arch": facts.arch,
            "is_virtual": facts.is_virtual,
            "last_user": facts.last_user,
            "last_restart": facts.last_restart,
        },
    });
    let answer = http::post(url, "/api/v1/rmm/enroll", body.to_string()).await?;
    let status = answer.status;
    let bytes = answer.bytes().await?;
    if !status.is_success() {
        let problem: Problem = serde_json::from_slice(&bytes).unwrap_or_default();
        return Err(Failure::new(if problem.detail.is_empty() {
            format!(
                "the server refused to enroll this device ({})",
                status.as_u16()
            )
        } else {
            problem.detail
        }));
    }
    let enrolled: Enrolled = serde_json::from_slice(&bytes).doing("reading the server's answer")?;
    let command_key = enrolled
        .command_key
        .map(|k| PublicKey::from_base64(&k))
        .transpose()
        .doing("reading the server's command key")?;
    Ok(Identity {
        command_key,
        server_url: enrolled.server_url.unwrap_or_else(|| url.to_owned()),
        device_id: enrolled.device_id,
        key,
    })
}
