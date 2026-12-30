// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices are made of and what is installed on them.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::extract::State;
use db::inventory::{Adapter, Disk, DiskKind, Hardware, Software, Volume};
use http::{ApiError, ApiResult, CurrentSession, Problem, agents::Peer, extract::Path};
use model::{AgentKind, DeviceId, OffsetDateTime};
use serde::Serialize;
use tokio::time::Instant;
use utoipa::ToSchema;
use wire::{InventoryPart, InventoryWanted};

use crate::{Rmm, devices::readable, metrics::clean};

/// More than any system has; the rest is left out.
const MOST_PROGRAMS: usize = 20_000;
const MOST_OF_A_KIND: usize = 500;
/// Parts that stopped coming are forgotten after this long.
const GIVE_UP: Duration = Duration::from_secs(5 * 60);

struct Partial {
    sha256: Vec<u8>,
    next: u32,
    hardware: wire::Hardware,
    software: Vec<wire::Software>,
    since: Instant,
}

/// Inventories of which not all parts are here yet.
#[derive(Clone, Default)]
pub struct Arriving(Arc<Mutex<HashMap<DeviceId, Partial>>>);

impl Arriving {
    /// Adds a part. Returns the whole once it is complete.
    fn add(&self, device: DeviceId, part: InventoryPart) -> Option<Partial> {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, p| p.since.elapsed() < GIVE_UP);
        if part.index == 0 {
            let whole = Partial {
                sha256: part.sha256.clone(),
                next: 0,
                hardware: part.hardware?,
                software: Vec::new(),
                since: Instant::now(),
            };
            all.insert(device, whole);
        }
        let whole = all.get_mut(&device)?;
        if whole.sha256 != part.sha256 || whole.next != part.index {
            all.remove(&device);
            return None;
        }
        whole.next += 1;
        let room = MOST_PROGRAMS.saturating_sub(whole.software.len());
        whole.software.extend(part.software.into_iter().take(room));
        if part.last { all.remove(&device) } else { None }
    }
}

fn size(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(0)
}

fn read_hardware(h: wire::Hardware) -> Hardware {
    let count = |n: u32| i32::try_from(n).unwrap_or(0);
    Hardware {
        manufacturer: clean(&h.manufacturer),
        model: clean(&h.model),
        serial_number: clean(&h.serial_number),
        firmware_version: clean(&h.firmware_version),
        cpu_model: clean(&h.cpu_model),
        cpu_cores: count(h.cpu_cores),
        cpu_threads: count(h.cpu_threads),
        memory_bytes: size(h.memory_bytes),
        disks: h
            .disks
            .into_iter()
            .take(MOST_OF_A_KIND)
            .map(|d| Disk {
                model: clean(&d.model),
                size_bytes: size(d.size_bytes),
                kind: match d.kind() {
                    wire::disk::Kind::Ssd => Some(DiskKind::Ssd),
                    wire::disk::Kind::HardDisk => Some(DiskKind::HardDisk),
                    wire::disk::Kind::Unspecified => None,
                },
            })
            .collect(),
        volumes: h
            .volumes
            .into_iter()
            .take(MOST_OF_A_KIND)
            .map(|v| Volume {
                name: clean(&v.name),
                file_system: clean(&v.file_system),
                size_bytes: size(v.size_bytes),
            })
            .collect(),
        adapters: h
            .adapters
            .into_iter()
            .take(MOST_OF_A_KIND)
            .map(|a| Adapter {
                name: clean(&a.name),
                hardware_address: clean(&a.hardware_address),
                ip_addresses: a
                    .ip_addresses
                    .iter()
                    .take(MOST_OF_A_KIND)
                    .map(|ip| clean(ip))
                    .collect(),
            })
            .collect(),
    }
}

const DATE: &[time::format_description::BorrowedFormatItem<'_>] =
    time::macros::format_description!("[year]-[month]-[day]");

fn read_software(s: Vec<wire::Software>) -> Vec<Software> {
    s.into_iter()
        .map(|s| Software {
            name: clean(&s.name),
            version: clean(&s.version),
            publisher: clean(&s.publisher),
            installed_on: time::Date::parse(&s.installed_on, DATE).ok(),
        })
        .filter(|s| !s.name.is_empty())
        .collect()
}

impl Rmm {
    pub(crate) async fn inventory_hash(&self, peer: Peer, sha256: &[u8]) -> Result<(), db::Error> {
        if sha256.len() == 32 && !db::inventory::confirm(&self.pool, peer.device, sha256).await? {
            self.agents
                .say(peer.device, AgentKind::Rmm, InventoryWanted {});
        }
        Ok(())
    }

    pub(crate) async fn inventory_part(
        &self,
        peer: Peer,
        part: InventoryPart,
    ) -> Result<(), db::Error> {
        if part.sha256.len() != 32 {
            return Ok(());
        }
        let Some(whole) = self.arriving.add(peer.device, part) else {
            return Ok(());
        };
        let mut tx = self.pool.begin().await?;
        db::inventory::replace(
            &mut tx,
            peer.device,
            &whole.sha256,
            &read_hardware(whole.hardware),
            &read_software(whole.software),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiskKindView {
    Ssd,
    HardDisk,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DiskView {
    pub model: String,
    pub size_bytes: i64,
    /// Null where the system does not tell.
    #[schema(required = true)]
    pub kind: Option<DiskKindView>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct VolumeView {
    /// Mount point or drive letter.
    pub name: String,
    pub file_system: String,
    pub size_bytes: i64,
    /// When the device last measured it; null until it has.
    #[schema(required = true)]
    pub used_bytes: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AdapterView {
    pub name: String,
    pub hardware_address: String,
    pub ip_addresses: Vec<String>,
}

/// What a device is made of. What its system does not tell is empty or 0.
#[derive(Debug, Serialize, ToSchema)]
pub struct HardwareView {
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub firmware_version: String,
    pub cpu_model: String,
    pub cpu_cores: i32,
    pub cpu_threads: i32,
    /// Installed.
    pub memory_bytes: i64,
    pub disks: Vec<DiskView>,
    pub volumes: Vec<VolumeView>,
    pub adapters: Vec<AdapterView>,
    /// When the device last said so.
    #[serde(with = "time::serde::rfc3339")]
    pub reported_at: OffsetDateTime,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceHardware {
    /// Null until the device has reported it.
    #[schema(required = true)]
    pub hardware: Option<HardwareView>,
}

/// A device's hardware, volumes and network adapters.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/hardware",
    tag = "rmm",
    operation_id = "getDeviceHardware",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The hardware", body = DeviceHardware),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn hardware(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceHardware>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let found = db::inventory::hardware(&mut *conn, device.id).await?;
    let measured = db::metrics::last_volumes(&mut *conn, device.id).await?;
    Ok(axum::Json(DeviceHardware {
        hardware: found.map(|(h, reported_at)| HardwareView {
            manufacturer: h.manufacturer,
            model: h.model,
            serial_number: h.serial_number,
            firmware_version: h.firmware_version,
            cpu_model: h.cpu_model,
            cpu_cores: h.cpu_cores,
            cpu_threads: h.cpu_threads,
            memory_bytes: h.memory_bytes,
            disks: h
                .disks
                .into_iter()
                .map(|d| DiskView {
                    model: d.model,
                    size_bytes: d.size_bytes,
                    kind: d.kind.map(|k| match k {
                        DiskKind::Ssd => DiskKindView::Ssd,
                        DiskKind::HardDisk => DiskKindView::HardDisk,
                    }),
                })
                .collect(),
            volumes: h
                .volumes
                .into_iter()
                .map(|v| VolumeView {
                    used_bytes: measured
                        .iter()
                        .find(|m| m.name == v.name)
                        .map(|m| m.used_bytes),
                    name: v.name,
                    file_system: v.file_system,
                    size_bytes: v.size_bytes,
                })
                .collect(),
            adapters: h
                .adapters
                .into_iter()
                .map(|a| AdapterView {
                    name: a.name,
                    hardware_address: a.hardware_address,
                    ip_addresses: a.ip_addresses,
                })
                .collect(),
            reported_at,
        }),
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SoftwareView {
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// `YYYY-MM-DD`; null when unknown.
    #[schema(required = true)]
    pub installed_on: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceSoftware {
    pub items: Vec<SoftwareView>,
    /// When the device last said so; null until it has.
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub reported_at: Option<OffsetDateTime>,
}

/// What is installed on a device, by name.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/software",
    tag = "rmm",
    operation_id = "getDeviceSoftware",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The software", body = DeviceSoftware),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn software(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceSoftware>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let reported_at = db::inventory::hardware(&mut *conn, device.id)
        .await?
        .map(|(_, at)| at);
    let items = db::inventory::software(&mut *conn, device.id).await?;
    Ok(axum::Json(DeviceSoftware {
        items: items
            .into_iter()
            .map(|s| SoftwareView {
                name: s.name,
                version: s.version,
                publisher: s.publisher,
                installed_on: s.installed_on.map(|d| d.to_string()),
            })
            .collect(),
        reported_at,
    }))
}
