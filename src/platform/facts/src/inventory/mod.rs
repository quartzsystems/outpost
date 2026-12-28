// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the device is made of and what is installed on it.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

use sysinfo::{CpuRefreshKind, Disks, Networks, System};
use wire::{Adapter, Hardware, Software, Volume};

use crate::measure;

/// What `platform` finds out by itself. What it cannot is empty.
#[derive(Default)]
struct Machine {
    manufacturer: String,
    model: String,
    serial_number: String,
    firmware_version: String,
    /// 0: what the system can use will do.
    memory_bytes: u64,
    disks: Vec<wire::Disk>,
}

/// Looks at everything, which takes a moment.
pub fn inventory() -> (Hardware, Vec<Software>) {
    let mut software = platform::software();
    for s in &mut software {
        for text in [&mut s.name, &mut s.version, &mut s.publisher] {
            *text = tidy(text);
        }
    }
    software.retain(|s| !s.name.is_empty());
    // In the same order every time, and each once.
    software.sort_by(|a, b| {
        (&a.name, &a.version, &a.publisher, &a.installed_on).cmp(&(
            &b.name,
            &b.version,
            &b.publisher,
            &b.installed_on,
        ))
    });
    software.dedup_by(|b, a| {
        (&a.name, &a.version, &a.publisher) == (&b.name, &b.version, &b.publisher)
    });
    (hardware(), software)
}

fn hardware() -> Hardware {
    let machine = platform::machine();
    let mut hardware = Hardware {
        manufacturer: known(&machine.manufacturer),
        model: known(&machine.model),
        serial_number: known(&machine.serial_number),
        firmware_version: known(&machine.firmware_version),
        memory_bytes: machine.memory_bytes,
        disks: machine.disks,
        volumes: volumes(),
        adapters: adapters(),
        ..Hardware::default()
    };
    let virtual_machine = crate::platform::is_virtual();
    for disk in &mut hardware.disks {
        disk.model = known(&disk.model);
        // A virtual disk says what it was set to say.
        if virtual_machine {
            disk.kind = wire::disk::Kind::Unspecified.into();
        }
    }
    if let Ok(mut system) = System::new() {
        system.refresh_cpu_list(CpuRefreshKind::nothing());
        hardware.cpu_threads = u32::try_from(system.cpus().len()).unwrap_or(0);
        hardware.cpu_model = system
            .cpus()
            .first()
            .map(|c| tidy(c.brand()))
            .unwrap_or_default();
        hardware.cpu_cores = System::physical_core_count()
            .ok()
            .and_then(|n| n.try_into().ok())
            .unwrap_or(0);
        if hardware.memory_bytes == 0 {
            system.refresh_memory();
            hardware.memory_bytes = system.total_memory();
        }
    }
    hardware
}

fn volumes() -> Vec<Volume> {
    let Ok(disks) = Disks::new_with_refreshed_list() else {
        return Vec::new();
    };
    measure::local(&disks)
        .into_iter()
        .map(|d| Volume {
            name: measure::name(d.mount_point()),
            file_system: d.file_system().to_string_lossy().into_owned(),
            size_bytes: d.total_space(),
        })
        .collect()
}

/// The physical adapters, connected or not. IP addresses that only reach the
/// next device are left out.
fn adapters() -> Vec<Adapter> {
    let networks = Networks::new_with_refreshed_list().ok();
    let addresses = |name: &str| {
        let mut found: Vec<_> = networks
            .iter()
            .flat_map(|all| all.iter())
            .filter(|(n, _)| *n == name)
            .flat_map(|(_, n)| n.ip_networks())
            .map(|ip| ip.addr)
            .filter(|ip| match ip {
                std::net::IpAddr::V4(ip) => !ip.is_link_local(),
                std::net::IpAddr::V6(ip) => !ip.is_unicast_link_local(),
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found.iter().map(ToString::to_string).collect()
    };
    let mut adapters: Vec<Adapter> = platform::adapters()
        .into_iter()
        .map(|(name, hardware_address)| Adapter {
            ip_addresses: addresses(&name),
            name,
            hardware_address,
        })
        .collect();
    adapters.sort_by(|a, b| a.name.cmp(&b.name));
    adapters
}

/// Without control characters and with single spaces.
fn tidy(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Empty for what makers leave in place of a name.
fn known(text: &str) -> String {
    const NOTHING: [&str; 14] = [
        "to be filled by o.e.m.",
        "to be filled by oem",
        "default string",
        "system manufacturer",
        "system product name",
        "system serial number",
        "not specified",
        "not applicable",
        "none",
        "n/a",
        "unknown",
        "invalid",
        "o.e.m.",
        "0",
    ];
    let text = tidy(text);
    if NOTHING.contains(&text.to_lowercase().as_str()) {
        String::new()
    } else {
        text
    }
}

/// YYYY-MM-DD, in UTC; empty for a time that is none.
#[cfg(unix)]
fn date_of(seconds: i64) -> String {
    if seconds <= 0 {
        return String::new();
    }
    // Days to a date of the Gregorian calendar, counting years from March.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let (month, next_year) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year_of_era + era * 400 + next_year;
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(unix)]
fn date(time: SystemTime) -> String {
    date_of(
        time.duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_has_an_inventory() {
        let (hardware, software) = inventory();
        println!("{hardware:#?}");
        println!(
            "{} programs, such as {:#?}",
            software.len(),
            software.first()
        );
        assert!(hardware.cpu_threads > 0 && hardware.memory_bytes > 1 << 28);
        assert!(!hardware.volumes.is_empty());
        for s in &software {
            assert!(!s.name.is_empty());
            assert!(
                s.installed_on.is_empty() || s.installed_on.len() == 10,
                "{s:?}"
            );
        }
        // The same again, or it would be sent every time.
        let again = inventory();
        assert_eq!(again.0, hardware);
        assert_eq!(again.1, software);
    }

    #[test]
    fn placeholders_are_no_names() {
        assert_eq!(known(" To be filled by  O.E.M. "), "");
        assert_eq!(known("PowerEdge\0 R650 "), "PowerEdge R650");
    }

    #[cfg(unix)]
    #[test]
    fn dates_are_of_the_calendar() {
        assert_eq!(date_of(0), "");
        assert_eq!(date_of(951_782_400), "2000-02-29");
        assert_eq!(date_of(1_700_000_000), "2023-11-14");
        assert_eq!(date_of(1_735_689_599), "2024-12-31");
        assert_eq!(date_of(1_735_689_600), "2025-01-01");
    }
}
