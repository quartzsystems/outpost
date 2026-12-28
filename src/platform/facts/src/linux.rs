// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Linux: from the files the kernel and systemd keep.

use std::{fs, path::Path};

use wire::{DeviceType, OsFamily};

pub const FAMILY: OsFamily = OsFamily::Linux;

fn line(path: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// The value of `key` in lines of `KEY=value`, with or without quotes.
fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.trim().trim_matches(['"', '\'']))
        .filter(|v| !v.is_empty())
}

pub fn host_name() -> Option<String> {
    line("/proc/sys/kernel/hostname")
}

pub fn os() -> (String, String) {
    let text = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    (
        value(&text, "NAME").unwrap_or("Linux").to_owned(),
        value(&text, "VERSION_ID").unwrap_or_default().to_owned(),
    )
}

/// One of systemd's session files.
#[derive(Debug, PartialEq, Eq)]
struct Session {
    user: String,
    /// At the machine itself, and in front.
    console: bool,
    graphical: bool,
    /// Microseconds since 1970.
    since: u64,
}

fn session(text: &str) -> Option<Session> {
    // Not the login screen's own, nor a service's.
    if value(text, "CLASS").is_some_and(|c| !c.starts_with("user")) {
        return None;
    }
    Some(Session {
        user: value(text, "USER")?.to_owned(),
        console: value(text, "SEAT").is_some() && value(text, "ACTIVE") == Some("1"),
        graphical: matches!(value(text, "TYPE"), Some("x11" | "wayland" | "mir")),
        since: value(text, "REALTIME")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
    })
}

fn sessions() -> Vec<Session> {
    let Ok(dir) = fs::read_dir("/run/systemd/sessions") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|entry| session(&fs::read_to_string(entry.path()).ok()?))
        .collect()
}

pub fn device_type() -> DeviceType {
    let display_manager = Path::new("/etc/systemd/system/display-manager.service");
    if fs::symlink_metadata(display_manager).is_ok() || sessions().iter().any(|s| s.graphical) {
        DeviceType::Desktop
    } else {
        DeviceType::Server
    }
}

pub fn is_virtual() -> bool {
    let model = |name: &str| line(&format!("/sys/class/dmi/id/{name}")).unwrap_or_default();
    super::is_virtual_model(&model("sys_vendor"), &model("product_name"))
        || super::under_hypervisor()
}

/// Who is at the console, who signed in last of those still here, or who
/// signed in last at all.
pub fn last_user() -> Option<String> {
    let mut sessions = sessions();
    sessions.sort_by_key(|s| (s.console, s.since));
    sessions
        .pop()
        .map(|s| s.user)
        .or_else(|| last_sign_in(&fs::read("/var/log/wtmp").ok()?))
}

/// The user of the last sign-in in a `wtmp` file (see utmp(5)).
fn last_sign_in(wtmp: &[u8]) -> Option<String> {
    const RECORD: usize = 384;
    const USER_PROCESS: i16 = 7;
    wtmp.as_chunks::<RECORD>()
        .0
        .iter()
        .rev()
        .find_map(|record| {
            if i16::from_ne_bytes([record[0], record[1]]) != USER_PROCESS {
                return None;
            }
            let name = &record[44..76];
            let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
            let name = String::from_utf8_lossy(&name[..end]).into_owned();
            (!name.is_empty()).then_some(name)
        })
}

pub fn last_restart() -> Option<i64> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let line = stat.lines().find_map(|l| l.strip_prefix("btime "))?;
    line.trim().parse().ok()
}

pub fn machine_id() -> Option<String> {
    line("/etc/machine-id")
        .or_else(|| line("/var/lib/dbus/machine-id"))
        // What an image has before its first start.
        .filter(|id| id != "uninitialized")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn session_files_are_read() {
        let text = "# This is private data. Do not parse.\nUID=1000\nUSER=sam\nACTIVE=1\n\
                    STATE=active\nREMOTE=0\nTYPE=wayland\nCLASS=user\nSEAT=seat0\n\
                    REALTIME=1700000000000000\n";
        assert_eq!(
            session(text).unwrap(),
            Session {
                user: "sam".into(),
                console: true,
                graphical: true,
                since: 1_700_000_000_000_000,
            }
        );
        let ssh = "USER=root\nACTIVE=1\nTYPE=tty\nCLASS=user\nREALTIME=1\n";
        assert!(!session(ssh).unwrap().console);
        assert_eq!(session("USER=gdm\nCLASS=greeter\nSEAT=seat0\n"), None);
    }

    #[test]
    fn the_last_sign_in_is_found() {
        let record = |kind: i16, user: &str| {
            let mut r = vec![0u8; 384];
            r[..2].copy_from_slice(&kind.to_ne_bytes());
            r[44..44 + user.len()].copy_from_slice(user.as_bytes());
            r
        };
        let wtmp = [
            record(7, "kim"),
            record(7, "sam"),
            record(8, ""),
            record(2, "reboot"),
        ];
        assert_eq!(last_sign_in(&wtmp.concat()).unwrap(), "sam");
        assert_eq!(last_sign_in(&[]), None);
    }

    #[test]
    fn os_release_is_read_with_and_without_quotes() {
        let text =
            "PRETTY_NAME=\"Debian GNU/Linux 13\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=13\n";
        assert_eq!(value(text, "NAME"), Some("Debian GNU/Linux"));
        assert_eq!(value(text, "VERSION_ID"), Some("13"));
        assert_eq!(value(text, "BUILD_ID"), None);
    }
}
