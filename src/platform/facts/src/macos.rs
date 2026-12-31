// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! macOS: from its own tools.

use wire::{DeviceType, OsFamily};

use super::ask;

pub const FAMILY: OsFamily = OsFamily::Macos;

fn sysctl(name: &str) -> Option<String> {
    ask("/usr/sbin/sysctl", &["-n", name])
}

/// Without the domain a network may have added.
pub fn host_name() -> Option<String> {
    ask("/usr/sbin/scutil", &["--get", "LocalHostName"])
        .or_else(|| sysctl("kern.hostname"))
        .and_then(|name| name.split('.').next().map(str::to_owned))
}

pub fn os() -> (String, String) {
    let version = ask("/usr/bin/sw_vers", &["-productVersion"]);
    ("macOS".to_owned(), version.unwrap_or_default())
}

pub fn device_type() -> DeviceType {
    DeviceType::Desktop
}

pub fn hypervisor() -> Option<super::Hypervisor> {
    None
}

pub fn is_virtual() -> bool {
    sysctl("kern.hv_vmm_present").as_deref() == Some("1")
}

/// Who is at the console, or who signed in last.
pub fn last_user() -> Option<String> {
    ask("/usr/bin/stat", &["-f", "%Su", "/dev/console"])
        // At the login window it belongs to root.
        .filter(|user| user != "root")
        .or_else(|| {
            ask(
                "/usr/bin/defaults",
                &[
                    "read",
                    "/Library/Preferences/com.apple.loginwindow",
                    "lastUserName",
                ],
            )
        })
}

/// `{ sec = 1700000000, usec = 0 } Tue Nov 14 …`
pub fn last_restart() -> Option<i64> {
    let text = sysctl("kern.boottime")?;
    let rest = text.split_once("sec = ")?.1;
    rest.split(',').next()?.trim().parse().ok()
}

/// Bytes received and sent by each physical adapter since it was started.
pub fn traffic() -> Vec<(String, u64, u64)> {
    let Ok(networks) = sysinfo::Networks::new_with_refreshed_list() else {
        return Vec::new();
    };
    networks
        .iter()
        .map(|(name, n)| (name.to_string_lossy().into_owned(), n))
        .filter(|(name, _)| is_physical(name))
        .map(|(name, n)| (name, n.total_received(), n.total_transmitted()))
        .collect()
}

/// Ethernet and Wi-Fi are `en0`, `en1` and so on.
pub fn is_physical(name: &str) -> bool {
    name.strip_prefix("en")
        .is_some_and(|n| n.parse::<u32>().is_ok())
}

/// The start volume is read-only, with the rest of its container behind it;
/// other read-only ones are disk images.
pub fn is_local(volume: &sysinfo::Disk) -> bool {
    let mount = volume.mount_point();
    mount == std::path::Path::new("/")
        || !(volume.is_read_only()
            || mount.starts_with("/System/Volumes")
            || mount.starts_with("/private"))
}

/// The line `"IOPlatformUUID" = "…"`.
pub fn machine_id() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("\"IOPlatformUUID\""))?;
    line.rsplit('"').nth(1).map(str::to_owned)
}
