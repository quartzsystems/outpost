// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices are made of and what is installed on them, as last reported.

use model::{DeviceId, OffsetDateTime};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::{PgConnection, PgExecutor};
use time::Date;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskKind {
    Ssd,
    HardDisk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub model: String,
    pub size_bytes: i64,
    /// `None` where the system does not tell.
    pub kind: Option<DiskKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub file_system: String,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapter {
    pub name: String,
    pub hardware_address: String,
    pub ip_addresses: Vec<String>,
    // Not from every agent and system.
    #[serde(default)]
    pub subnets: Vec<String>,
    #[serde(default)]
    pub gateways: Vec<String>,
    #[serde(default)]
    pub dhcp_enabled: Option<bool>,
    #[serde(default)]
    pub dhcp_server: String,
}

/// An address that a DHCP server lent, by the device's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    /// The adapter's name.
    pub adapter: String,
    #[serde(with = "time::serde::rfc3339::option")]
    pub obtained: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Tpm {
    pub present: bool,
    /// `None` where the system does not tell, as elsewhere here.
    pub enabled: Option<bool>,
    pub activated: Option<bool>,
    pub owned: Option<bool>,
    pub manufacturer: String,
    pub manufacturer_version: String,
    pub specification: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphicsCard {
    pub name: String,
    /// 0 while it shows nothing.
    pub width: i32,
    pub height: i32,
    pub video_processor: String,
    pub availability: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeripheralKind {
    Monitor,
    Printer,
    Keyboard,
    Mouse,
    Camera,
    Audio,
    Usb,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peripheral {
    pub kind: PeripheralKind,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Administrator,
    Standard,
    Guest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAccount {
    pub name: String,
    pub kind: AccountKind,
    pub enabled: Option<bool>,
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    Folder,
    Printer,
    Device,
    Ipc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub name: String,
    pub caption: String,
    pub kind: ShareKind,
    pub administrative: bool,
    pub access: String,
    pub path: String,
}

/// What only some devices have or tell. `None` for what has not been
/// reported, which is so for all of it with older agents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sections {
    pub tpm: Option<Tpm>,
    pub graphics_cards: Option<Vec<GraphicsCard>>,
    pub peripherals: Option<Vec<Peripheral>>,
    pub user_accounts: Option<Vec<UserAccount>>,
    pub shares: Option<Vec<Share>>,
    /// The names of the fields that the system does not have or tell.
    pub not_available: Vec<String>,
    pub leases: Vec<Lease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hardware {
    /// Empty where its firmware tells none, and from older agents.
    pub system_uuid: String,
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub firmware_version: String,
    pub cpu_model: String,
    pub cpu_cores: i32,
    pub cpu_threads: i32,
    pub memory_bytes: i64,
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub adapters: Vec<Adapter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Software {
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub installed_on: Option<Date>,
}

/// Notes that the device still has the inventory with this hash, and until
/// when its addresses are lent. False if the server has another one, or none,
/// or has it from before it knew of the sections.
pub async fn confirm<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    sha256: &[u8],
    leases: &[Lease],
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"with known as (
             update rmm_device_hardware h set reported_at = now()
             from rmm_device_sections s
             where h.device_id = $1 and h.sha256 = $2 and s.device_id = h.device_id
             returning h.device_id
           ), renewed as (
             update rmm_device_sections s set leases = $3
             from known k where s.device_id = k.device_id and s.leases <> $3
           )
           select exists (select 1 from known) as "known!""#,
        device.as_uuid(),
        sha256,
        json(leases)?,
    )
    .fetch_one(ex)
    .await?)
}

fn json<T: Serialize + ?Sized>(items: &T) -> Result<serde_json::Value, Error> {
    serde_json::to_value(items).map_err(|e| Error::Corrupt(e.to_string()))
}

fn read<T: DeserializeOwned>(items: serde_json::Value) -> Result<T, Error> {
    serde_json::from_value(items).map_err(|e| Error::Corrupt(e.to_string()))
}

/// Each once, with a space between two.
fn joined(addresses: impl Iterator<Item = String>) -> String {
    let mut all: Vec<String> = Vec::new();
    for a in addresses {
        if !a.is_empty() && !all.contains(&a) {
            all.push(a);
        }
    }
    all.join(" ")
}

/// Those that are valid, as the database reads them.
fn ip_addresses(adapters: &[Adapter]) -> String {
    let all = adapters.iter().flat_map(|a| &a.ip_addresses);
    joined(all.filter_map(|ip| Some(ip.parse::<std::net::IpAddr>().ok()?.to_string())))
}

fn mac_addresses(adapters: &[Adapter]) -> String {
    joined(
        adapters
            .iter()
            .map(|a| a.hardware_address.split_whitespace().collect()),
    )
}

/// Replaces a device's inventory. Call it in a transaction.
pub async fn replace(
    conn: &mut PgConnection,
    device: DeviceId,
    sha256: &[u8],
    h: &Hardware,
    sections: &Sections,
    software: &[Software],
) -> Result<(), Error> {
    sqlx::query!(
        "insert into rmm_device_hardware
           (device_id, sha256, manufacturer, model, serial_number, firmware_version, cpu_model,
            cpu_cores, cpu_threads, memory_bytes, disks, volumes, adapters, ip_addresses,
            mac_addresses, system_uuid, uuid_key)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
         on conflict (device_id) do update set
            sha256 = excluded.sha256, manufacturer = excluded.manufacturer,
            model = excluded.model, serial_number = excluded.serial_number,
            firmware_version = excluded.firmware_version, cpu_model = excluded.cpu_model,
            cpu_cores = excluded.cpu_cores, cpu_threads = excluded.cpu_threads,
            memory_bytes = excluded.memory_bytes, disks = excluded.disks,
            volumes = excluded.volumes, adapters = excluded.adapters,
            ip_addresses = excluded.ip_addresses, mac_addresses = excluded.mac_addresses,
            system_uuid = excluded.system_uuid, uuid_key = excluded.uuid_key,
            reported_at = now(), changed_at = now()",
        device.as_uuid(),
        sha256,
        h.manufacturer,
        h.model,
        h.serial_number,
        h.firmware_version,
        h.cpu_model,
        h.cpu_cores,
        h.cpu_threads,
        h.memory_bytes,
        json(&h.disks)?,
        json(&h.volumes)?,
        json(&h.adapters)?,
        ip_addresses(&h.adapters),
        mac_addresses(&h.adapters),
        h.system_uuid,
        model::uuid_key(&h.system_uuid),
    )
    .execute(&mut *conn)
    .await?;
    let known = |part: Option<Result<serde_json::Value, Error>>| part.transpose();
    let s = sections;
    sqlx::query!(
        "insert into rmm_device_sections
           (device_id, tpm, graphics_cards, peripherals, user_accounts, shares, not_available,
            leases)
         values ($1, $2, $3, $4, $5, $6, $7, $8)
         on conflict (device_id) do update set
            tpm = excluded.tpm, graphics_cards = excluded.graphics_cards,
            peripherals = excluded.peripherals, user_accounts = excluded.user_accounts,
            shares = excluded.shares, not_available = excluded.not_available,
            leases = excluded.leases",
        device.as_uuid(),
        known(s.tpm.as_ref().map(json))?,
        known(s.graphics_cards.as_ref().map(json))?,
        known(s.peripherals.as_ref().map(json))?,
        known(s.user_accounts.as_ref().map(json))?,
        known(s.shares.as_ref().map(json))?,
        &s.not_available,
        json(&s.leases)?,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "delete from rmm_device_software where device_id = $1",
        device.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    let column = |f: fn(&Software) -> &String| software.iter().map(f).cloned().collect::<Vec<_>>();
    let dates: Vec<Option<Date>> = software.iter().map(|s| s.installed_on).collect();
    sqlx::query!(
        "insert into rmm_device_software (device_id, name, version, publisher, installed_on)
         select $1, * from unnest($2::text[], $3::text[], $4::text[], $5::date[])",
        device.as_uuid(),
        &column(|s| &s.name),
        &column(|s| &s.version),
        &column(|s| &s.publisher),
        &dates as &[Option<Date>],
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A device's hardware and when it last reported it, if it ever has.
pub async fn hardware<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Option<(Hardware, OffsetDateTime)>, Error> {
    sqlx::query!(
        "select manufacturer, model, serial_number, firmware_version, cpu_model, cpu_cores,
                cpu_threads, memory_bytes, disks, volumes, adapters, system_uuid, reported_at
         from rmm_device_hardware where device_id = $1",
        device.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .map(|r| {
        Ok((
            Hardware {
                system_uuid: r.system_uuid,
                manufacturer: r.manufacturer,
                model: r.model,
                serial_number: r.serial_number,
                firmware_version: r.firmware_version,
                cpu_model: r.cpu_model,
                cpu_cores: r.cpu_cores,
                cpu_threads: r.cpu_threads,
                memory_bytes: r.memory_bytes,
                disks: read(r.disks)?,
                volumes: read(r.volumes)?,
                adapters: read(r.adapters)?,
            },
            r.reported_at,
        ))
    })
    .transpose()
}

/// What else a device has told; nothing if it has not.
pub async fn sections<'e>(ex: impl PgExecutor<'e>, device: DeviceId) -> Result<Sections, Error> {
    let found = sqlx::query!(
        "select tpm, graphics_cards, peripherals, user_accounts, shares, not_available, leases
         from rmm_device_sections where device_id = $1",
        device.as_uuid()
    )
    .fetch_optional(ex)
    .await?;
    let Some(r) = found else {
        return Ok(Sections::default());
    };
    Ok(Sections {
        tpm: r.tpm.map(read).transpose()?,
        graphics_cards: r.graphics_cards.map(read).transpose()?,
        peripherals: r.peripherals.map(read).transpose()?,
        user_accounts: r.user_accounts.map(read).transpose()?,
        shares: r.shares.map(read).transpose()?,
        not_available: r.not_available,
        leases: read(r.leases)?,
    })
}

/// A device's software by name.
pub async fn software<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Vec<Software>, Error> {
    Ok(sqlx::query!(
        "select name, version, publisher, installed_on from rmm_device_software
         where device_id = $1 order by lower(name), version",
        device.as_uuid()
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Software {
        name: r.name,
        version: r.version,
        publisher: r.publisher,
        installed_on: r.installed_on,
    })
    .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sqlx::PgPool;

    use super::*;
    use crate::enrollment::tests::{enroll, facts, site};

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn an_inventory_is_replaced_as_a_whole(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        assert!(hardware(&mut *conn, device).await.unwrap().is_none());
        assert!(!confirm(&mut *conn, device, &[1; 32], &[]).await.unwrap());

        let h = Hardware {
            model: "R650".into(),
            memory_bytes: 1 << 36,
            disks: vec![Disk {
                model: "NVMe".into(),
                size_bytes: 1 << 40,
                kind: Some(DiskKind::Ssd),
            }],
            ..Hardware::default()
        };
        let program = |name: &str| Software {
            name: name.into(),
            version: "1".into(),
            publisher: String::new(),
            installed_on: Date::from_ordinal_date(2026, 40).ok(),
        };
        let two = [program("b"), program("A")];
        let some = Sections {
            peripherals: Some(vec![Peripheral {
                kind: PeripheralKind::Monitor,
                name: "U2723QE".into(),
                description: String::new(),
            }]),
            shares: Some(Vec::new()),
            not_available: vec!["tpm".into()],
            ..Sections::default()
        };
        replace(conn, device, &[1; 32], &h, &some, &two)
            .await
            .unwrap();
        assert_eq!(sections(&mut *conn, device).await.unwrap(), some);
        assert!(confirm(&mut *conn, device, &[1; 32], &[]).await.unwrap());
        assert_eq!(hardware(&mut *conn, device).await.unwrap().unwrap().0, h);
        // A renewed lease is noted, and is no change.
        let changed = "select changed_at from rmm_device_hardware";
        let before: OffsetDateTime = sqlx::query_scalar(changed)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        let lease = Lease {
            adapter: "eth0".into(),
            obtained: OffsetDateTime::from_unix_timestamp(1_700_000_000).ok(),
            expires: None,
        };
        let leases = std::slice::from_ref(&lease);
        assert!(confirm(&mut *conn, device, &[1; 32], leases).await.unwrap());
        assert_eq!(sections(&mut *conn, device).await.unwrap().leases, leases);
        let after: OffsetDateTime = sqlx::query_scalar(changed)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(after, before);
        let names = |s: Vec<Software>| s.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(
            names(software(&mut *conn, device).await.unwrap()),
            ["A", "b"]
        );
        replace(conn, device, &[2; 32], &h, &Sections::default(), &two[..1])
            .await
            .unwrap();
        let old = sections(&mut *conn, device).await.unwrap();
        assert_eq!(old, Sections::default());
        assert_eq!(names(software(&mut *conn, device).await.unwrap()), ["b"]);
        assert!(!confirm(&mut *conn, device, &[1; 32], &[]).await.unwrap());
        // From before there were sections: it is asked for once more.
        sqlx::query("delete from rmm_device_sections")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert!(!confirm(&mut *conn, device, &[2; 32], &[]).await.unwrap());
    }
}
