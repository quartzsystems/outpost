// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows: mostly from the registry.

use std::time::{SystemTime, UNIX_EPOCH};

use windows_registry::LOCAL_MACHINE;
use wire::{DeviceType, OsFamily};

use super::Hypervisor;

pub const FAMILY: OsFamily = OsFamily::Windows;

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
/// The first build that is Windows 11; the registry still calls it 10.
const WINDOWS_11: u32 = 22000;

fn text(key: &str, value: &str) -> Option<String> {
    let text = LOCAL_MACHINE.open(key).ok()?.get_string(value).ok()?;
    let text = text.trim_matches(['\0', ' ']);
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn host_name() -> Option<String> {
    text(
        r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters",
        "Hostname",
    )
}

/// For example "Windows 11 Pro" and "24H2 (26100.2033)".
pub fn os() -> (String, String) {
    let mut name = text(VERSION, "ProductName").unwrap_or_else(|| "Windows".to_owned());
    let build = text(VERSION, "CurrentBuild").unwrap_or_default();
    if build.parse::<u32>().is_ok_and(|b| b >= WINDOWS_11) {
        name = name.replacen("Windows 10", "Windows 11", 1);
    }
    let revision = LOCAL_MACHINE
        .open(VERSION)
        .and_then(|k| k.get_u32("UBR"))
        .map_or_else(|_| String::new(), |r| format!(".{r}"));
    let version = match text(VERSION, "DisplayVersion").or_else(|| text(VERSION, "ReleaseId")) {
        Some(release) => format!("{release} ({build}{revision})"),
        None => format!("{build}{revision}"),
    };
    (name, version)
}

/// Windows Server with the Hyper-V role. Not a desktop's Windows: there it is
/// a tool of its user, or only what other features are built on.
pub fn hypervisor() -> Option<Hypervisor> {
    let has_role = LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Services\vmms")
        .is_ok();
    (has_role && device_type() == DeviceType::Server).then_some(Hypervisor::HyperV)
}

pub fn device_type() -> DeviceType {
    match text(
        r"SYSTEM\CurrentControlSet\Control\ProductOptions",
        "ProductType",
    )
    .as_deref()
    {
        Some("WinNT") => DeviceType::Desktop,
        _ => DeviceType::Server,
    }
}

pub fn is_virtual() -> bool {
    const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    let model = |value| text(BIOS, value).unwrap_or_default();
    super::is_virtual_model(&model("SystemManufacturer"), &model("SystemProductName"))
        || super::under_hypervisor()
}

/// Who is at the console, or who signed in last.
pub fn last_user() -> Option<String> {
    service::os::console_user().or_else(|| {
        let last = text(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\LogonUI",
            "LastLoggedOnSAMUser",
        )?;
        // DOMAIN\user
        last.rsplit('\\').next().map(str::to_owned)
    })
}

pub fn last_restart() -> Option<i64> {
    let started = SystemTime::now().checked_sub(service::os::uptime())?;
    i64::try_from(started.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// Bytes received and sent by each physical adapter since it was started.
pub fn traffic() -> Vec<(String, u64, u64)> {
    service::os::adapters()
        .into_iter()
        .map(|a| (a.name, a.received, a.sent))
        .collect()
}

pub fn is_local(volume: &sysinfo::Disk) -> bool {
    !volume.is_read_only()
}

pub fn machine_id() -> Option<String> {
    text(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid")
}
