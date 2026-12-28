// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows: from the firmware, the disks' drivers and the registry.

use sysinfo::Product;
use windows_registry::{Key, LOCAL_MACHINE, USERS};
use wire::{Disk, Software, disk};

use super::Machine;

pub fn machine() -> Machine {
    let bios = LOCAL_MACHINE.open(r"HARDWARE\DESCRIPTION\System\BIOS").ok();
    let bios = |value: &str| {
        bios.as_ref()
            .and_then(|k| k.get_string(value).ok())
            .unwrap_or_default()
    };
    Machine {
        manufacturer: bios("SystemManufacturer"),
        model: bios("SystemProductName"),
        serial_number: Product::serial_number().unwrap_or_default(),
        firmware_version: bios("BIOSVersion"),
        memory_bytes: service::os::installed_memory().unwrap_or(0),
        disks: service::os::disks()
            .into_iter()
            .map(|d| Disk {
                model: d.model,
                size_bytes: d.size_bytes,
                kind: match d.rotates {
                    Some(true) => disk::Kind::HardDisk,
                    Some(false) => disk::Kind::Ssd,
                    None => disk::Kind::Unspecified,
                }
                .into(),
            })
            .collect(),
    }
}

/// The physical network adapters with their hardware addresses.
pub fn adapters() -> Vec<(String, String)> {
    service::os::adapters()
        .into_iter()
        .map(|a| {
            let address: Vec<_> = a
                .hardware_address
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            (a.name, address.join(":"))
        })
        .collect()
}

/// What Windows lists as installed: for the device, and for each user who is
/// signed in.
pub fn software() -> Vec<Software> {
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL_32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut found = Vec::new();
    let mut look = |root: &Key, path: &str| {
        let Ok(list) = root.open(path) else { return };
        let Ok(names) = list.keys() else { return };
        found.extend(
            names
                .filter_map(|name| list.open(name).ok())
                .filter_map(|k| program(&k)),
        );
    };
    look(LOCAL_MACHINE, UNINSTALL);
    look(LOCAL_MACHINE, UNINSTALL_32);
    if let Ok(users) = USERS.keys() {
        // The others are Windows' own and their classes.
        for user in users.filter(|u| u.starts_with("S-1-5-21-") && !u.ends_with("_Classes")) {
            look(USERS, &format!(r"{user}\{UNINSTALL}"));
        }
    }
    found
}

/// As Windows' own list decides: with a name, not a part of something else or
/// of Windows, and not an update.
fn program(key: &Key) -> Option<Software> {
    let text = |value: &str| key.get_string(value).unwrap_or_default();
    let name = text("DisplayName");
    let kind = text("ReleaseType");
    if name.trim().is_empty()
        || key.get_u32("SystemComponent").is_ok_and(|v| v == 1)
        || !text("ParentKeyName").is_empty()
        || ["Update", "Hotfix", "Security Update", "ServicePack"].contains(&kind.as_str())
    {
        return None;
    }
    Some(Software {
        name,
        version: text("DisplayVersion"),
        publisher: text("Publisher"),
        installed_on: install_date(&text("InstallDate")),
    })
}

/// "20260304", as it should be; some installers write it in their own way.
fn install_date(text: &str) -> String {
    let number = |range| text.get(range).and_then(|t: &str| t.parse::<u32>().ok());
    match (text.len(), number(0..4), number(4..6), number(6..8)) {
        (8, Some(y @ 1990..), Some(m @ 1..=12), Some(d @ 1..=31)) => format!("{y}-{m:02}-{d:02}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dates_are_read() {
        assert_eq!(install_date("20260304"), "2026-03-04");
        assert_eq!(install_date("3/4/2026"), "");
        assert_eq!(install_date("20261399"), "");
        assert_eq!(install_date(""), "");
    }
}
