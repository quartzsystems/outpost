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
use db::inventory::{
    AccountKind, Adapter, Disk, DiskKind, GraphicsCard, Hardware, Lease, Peripheral,
    PeripheralKind, Sections, Share, ShareKind, Software, Tpm, UserAccount, Volume,
};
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

fn few(texts: &[String]) -> Vec<String> {
    let texts = texts.iter().take(MOST_OF_A_KIND);
    texts.map(|t| clean(t)).collect()
}

fn read_leases(leases: &[wire::Lease]) -> Vec<Lease> {
    let time = |t: i64| {
        (t > 0)
            .then(|| OffsetDateTime::from_unix_timestamp(t).ok())
            .flatten()
    };
    leases
        .iter()
        .take(MOST_OF_A_KIND)
        .map(|l| Lease {
            adapter: clean(&l.adapter),
            obtained: time(l.obtained),
            expires: time(l.expires),
        })
        .collect()
}

fn some_of<W, T>(items: Vec<W>, read: impl Fn(W) -> T) -> Vec<T> {
    items.into_iter().take(MOST_OF_A_KIND).map(read).collect()
}

/// What the device says beside its hardware, taken out of it.
fn read_sections(h: &mut wire::Hardware) -> Sections {
    let pixels = |n: u32| i32::try_from(n).unwrap_or(0);
    let not_available = h.not_available().filter_map(|s| {
        Some(match s {
            wire::Section::Tpm => InventorySection::Tpm,
            wire::Section::GraphicsCards => InventorySection::GraphicsCards,
            wire::Section::Peripherals => InventorySection::Peripherals,
            wire::Section::UserAccounts => InventorySection::UserAccounts,
            wire::Section::Shares => InventorySection::Shares,
            wire::Section::Unspecified => return None,
        })
    });
    let mut not_available: Vec<String> = not_available.map(|s| s.name().to_owned()).collect();
    not_available.sort_unstable();
    not_available.dedup();
    Sections {
        not_available,
        leases: read_leases(&h.leases),
        tpm: h.tpm.take().map(|t| Tpm {
            present: t.present,
            enabled: t.enabled,
            activated: t.activated,
            owned: t.owned,
            manufacturer: clean(&t.manufacturer),
            manufacturer_version: clean(&t.manufacturer_version),
            specification: clean(&t.specification),
        }),
        graphics_cards: h.graphics_cards.take().map(|all| {
            some_of(all.items, |c| GraphicsCard {
                name: clean(&c.name),
                width: pixels(c.width),
                height: pixels(c.height),
                video_processor: clean(&c.video_processor),
                availability: clean(&c.availability),
            })
        }),
        peripherals: h.peripherals.take().map(|all| {
            some_of(all.items, |p| Peripheral {
                kind: match p.kind() {
                    wire::peripheral::Kind::Monitor => PeripheralKind::Monitor,
                    wire::peripheral::Kind::Printer => PeripheralKind::Printer,
                    wire::peripheral::Kind::Keyboard => PeripheralKind::Keyboard,
                    wire::peripheral::Kind::Mouse => PeripheralKind::Mouse,
                    wire::peripheral::Kind::Camera => PeripheralKind::Camera,
                    wire::peripheral::Kind::Audio => PeripheralKind::Audio,
                    wire::peripheral::Kind::Usb | wire::peripheral::Kind::Unspecified => {
                        PeripheralKind::Usb
                    }
                },
                name: clean(&p.name),
                description: clean(&p.description),
            })
        }),
        user_accounts: h.user_accounts.take().map(|all| {
            some_of(all.items, |a| UserAccount {
                kind: match a.kind() {
                    wire::user_account::Kind::Administrator => AccountKind::Administrator,
                    wire::user_account::Kind::Guest => AccountKind::Guest,
                    _ => AccountKind::Standard,
                },
                name: clean(&a.name),
                enabled: a.enabled,
                locked: a.locked,
            })
        }),
        shares: h.shares.take().map(|all| {
            some_of(all.items, |s| Share {
                kind: match s.kind() {
                    wire::share::Kind::Printer => ShareKind::Printer,
                    wire::share::Kind::Device => ShareKind::Device,
                    wire::share::Kind::Ipc => ShareKind::Ipc,
                    _ => ShareKind::Folder,
                },
                name: clean(&s.name),
                caption: clean(&s.caption),
                administrative: s.administrative,
                access: clean(&s.access),
                path: clean(&s.path),
            })
        }),
    }
}

fn read_hardware(h: wire::Hardware) -> Hardware {
    let count = |n: u32| i32::try_from(n).unwrap_or(0);
    Hardware {
        manufacturer: clean(&h.manufacturer),
        model: clean(&h.model),
        serial_number: clean(&h.serial_number),
        firmware_version: clean(&h.firmware_version),
        system_uuid: clean(&h.system_uuid),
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
                subnets: few(&a.subnets),
                gateways: few(&a.gateways),
                dhcp_enabled: a.dhcp_enabled,
                dhcp_server: clean(&a.dhcp_server),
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
    pub(crate) async fn inventory_hash(
        &self,
        peer: Peer,
        hash: &wire::InventoryHash,
    ) -> Result<(), db::Error> {
        let leases = read_leases(&hash.leases);
        if hash.sha256.len() == 32
            && !db::inventory::confirm(&self.pool, peer.device, &hash.sha256, &leases).await?
        {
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
        let Some(mut whole) = self.arriving.add(peer.device, part) else {
            return Ok(());
        };
        let sections = read_sections(&mut whole.hardware);
        let mut tx = self.pool.begin().await?;
        db::inventory::replace(
            &mut tx,
            peer.device,
            &whole.sha256,
            &read_hardware(whole.hardware),
            &sections,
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
    /// One for each address: "255.255.255.0" or "/64". None from older agents.
    pub subnets: Vec<String>,
    pub gateways: Vec<String>,
    /// Null where the system does not tell.
    #[schema(required = true)]
    pub dhcp_enabled: Option<bool>,
    pub dhcp_server: String,
    /// By the device's clock.
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub lease_obtained: Option<OffsetDateTime>,
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub lease_expires: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TpmView {
    pub present: bool,
    /// Null where the system does not tell.
    #[schema(required = true)]
    pub enabled: Option<bool>,
    #[schema(required = true)]
    pub activated: Option<bool>,
    #[schema(required = true)]
    pub owned: Option<bool>,
    pub manufacturer: String,
    pub manufacturer_version: String,
    pub specification: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GraphicsCardView {
    pub name: String,
    /// 0 while it shows nothing.
    pub width: i32,
    pub height: i32,
    pub video_processor: String,
    pub availability: String,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeripheralKindView {
    Monitor,
    Printer,
    Keyboard,
    Mouse,
    Camera,
    Audio,
    Usb,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PeripheralView {
    pub kind: PeripheralKindView,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountKindView {
    Administrator,
    Standard,
    Guest,
}

/// An account that is the device's own, not a domain's.
#[derive(Debug, Serialize, ToSchema)]
pub struct UserAccountView {
    pub name: String,
    pub kind: AccountKindView,
    /// Null where the system does not tell.
    #[schema(required = true)]
    pub enabled: Option<bool>,
    #[schema(required = true)]
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShareKindView {
    Folder,
    Printer,
    Device,
    Ipc,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ShareView {
    pub name: String,
    pub caption: String,
    pub kind: ShareKindView,
    /// Made by the system, for administrators.
    pub administrative: bool,
    /// Who may use it and how.
    pub access: String,
    pub path: String,
}

/// A part of the inventory that not every system has or tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InventorySection {
    Tpm,
    GraphicsCards,
    Peripherals,
    UserAccounts,
    Shares,
}

impl InventorySection {
    const ALL: [Self; 5] = [
        Self::Tpm,
        Self::GraphicsCards,
        Self::Peripherals,
        Self::UserAccounts,
        Self::Shares,
    ];

    /// As it is stored.
    const fn name(self) -> &'static str {
        match self {
            Self::Tpm => "tpm",
            Self::GraphicsCards => "graphics_cards",
            Self::Peripherals => "peripherals",
            Self::UserAccounts => "user_accounts",
            Self::Shares => "shares",
        }
    }
}

/// What a device is made of. What its system does not tell is empty or 0.
#[derive(Debug, Serialize, ToSchema)]
pub struct HardwareView {
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub firmware_version: String,
    /// By which a hypervisor knows it as one of its virtual machines. Empty
    /// in a container, and from older agents.
    pub system_uuid: String,
    pub cpu_model: String,
    pub cpu_cores: i32,
    pub cpu_threads: i32,
    /// Installed.
    pub memory_bytes: i64,
    pub disks: Vec<DiskView>,
    pub volumes: Vec<VolumeView>,
    pub adapters: Vec<AdapterView>,
    /// Null, as the four after it, where `not_available` names it, and from
    /// agents that are too old to report it.
    #[schema(required = true)]
    pub tpm: Option<TpmView>,
    #[schema(required = true)]
    pub graphics_cards: Option<Vec<GraphicsCardView>>,
    #[schema(required = true)]
    pub peripherals: Option<Vec<PeripheralView>>,
    #[schema(required = true)]
    pub user_accounts: Option<Vec<UserAccountView>>,
    #[schema(required = true)]
    pub shares: Option<Vec<ShareView>>,
    /// What the device's system does not have or tell.
    pub not_available: Vec<InventorySection>,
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
    let sections = db::inventory::sections(&mut *conn, device.id).await?;
    let measured = db::metrics::last_volumes(&mut *conn, device.id).await?;
    Ok(axum::Json(DeviceHardware {
        hardware: found.map(|(h, at)| hardware_view(h, at, sections, &measured)),
    }))
}

fn hardware_view(
    h: Hardware,
    reported_at: OffsetDateTime,
    sections: Sections,
    measured: &[db::metrics::VolumeUse],
) -> HardwareView {
    let leases = sections.leases;
    let lease = |adapter: &str| leases.iter().find(|l| l.adapter == adapter);
    HardwareView {
        manufacturer: h.manufacturer,
        model: h.model,
        serial_number: h.serial_number,
        firmware_version: h.firmware_version,
        system_uuid: h.system_uuid,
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
                lease_obtained: lease(&a.name).and_then(|l| l.obtained),
                lease_expires: lease(&a.name).and_then(|l| l.expires),
                subnets: a.subnets,
                gateways: a.gateways,
                dhcp_enabled: a.dhcp_enabled,
                dhcp_server: a.dhcp_server,
                name: a.name,
                hardware_address: a.hardware_address,
                ip_addresses: a.ip_addresses,
            })
            .collect(),
        tpm: sections.tpm.map(|t| TpmView {
            present: t.present,
            enabled: t.enabled,
            activated: t.activated,
            owned: t.owned,
            manufacturer: t.manufacturer,
            manufacturer_version: t.manufacturer_version,
            specification: t.specification,
        }),
        graphics_cards: sections.graphics_cards.map(|all| {
            all.into_iter()
                .map(|c| GraphicsCardView {
                    name: c.name,
                    width: c.width,
                    height: c.height,
                    video_processor: c.video_processor,
                    availability: c.availability,
                })
                .collect()
        }),
        peripherals: sections.peripherals.map(|all| {
            all.into_iter()
                .map(|p| PeripheralView {
                    kind: match p.kind {
                        PeripheralKind::Monitor => PeripheralKindView::Monitor,
                        PeripheralKind::Printer => PeripheralKindView::Printer,
                        PeripheralKind::Keyboard => PeripheralKindView::Keyboard,
                        PeripheralKind::Mouse => PeripheralKindView::Mouse,
                        PeripheralKind::Camera => PeripheralKindView::Camera,
                        PeripheralKind::Audio => PeripheralKindView::Audio,
                        PeripheralKind::Usb => PeripheralKindView::Usb,
                    },
                    name: p.name,
                    description: p.description,
                })
                .collect()
        }),
        user_accounts: sections.user_accounts.map(|all| {
            all.into_iter()
                .map(|a| UserAccountView {
                    name: a.name,
                    kind: match a.kind {
                        AccountKind::Administrator => AccountKindView::Administrator,
                        AccountKind::Standard => AccountKindView::Standard,
                        AccountKind::Guest => AccountKindView::Guest,
                    },
                    enabled: a.enabled,
                    locked: a.locked,
                })
                .collect()
        }),
        shares: sections.shares.map(|all| {
            all.into_iter()
                .map(|s| ShareView {
                    name: s.name,
                    caption: s.caption,
                    kind: match s.kind {
                        ShareKind::Folder => ShareKindView::Folder,
                        ShareKind::Printer => ShareKindView::Printer,
                        ShareKind::Device => ShareKindView::Device,
                        ShareKind::Ipc => ShareKindView::Ipc,
                    },
                    administrative: s.administrative,
                    access: s.access,
                    path: s.path,
                })
                .collect()
        }),
        not_available: InventorySection::ALL
            .into_iter()
            .filter(|s| sections.not_available.iter().any(|n| n == s.name()))
            .collect(),
        reported_at,
    }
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
