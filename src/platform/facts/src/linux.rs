// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Linux: from the files the kernel and systemd keep.

use std::{fs, path::Path};

use wire::{DeviceType, OsFamily};

use super::Hypervisor;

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
    sessions_in(Path::new("/run/systemd/sessions"))
}

fn sessions_in(dir: &Path) -> Vec<Session> {
    let Ok(dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    dir.flatten()
        // Beside each file may be a pipe, `ID.ref`: reading that would last
        // until the person signs out.
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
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

/// Proxmox VE has its tools where only its packages put them.
pub fn hypervisor() -> Option<Hypervisor> {
    is_proxmox(Path::new("/")).then_some(Hypervisor::Proxmox)
}

fn is_proxmox(root: &Path) -> bool {
    ["usr/bin/pvesh", "usr/sbin/qm"]
        .iter()
        .all(|tool| root.join(tool).is_file())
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

/// Bytes received and sent by each physical adapter since it was started.
pub fn traffic() -> Vec<(String, u64, u64)> {
    let Ok(dir) = fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    let names: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n != "lo")
        .collect();
    let at = |name: &str, what: &str| Path::new("/sys/class/net").join(name).join(what);
    let physical: Vec<&String> = names.iter().filter(|n| is_physical(n)).collect();
    // A container has only virtual ones.
    let counted = if physical.is_empty() {
        names.iter().collect()
    } else {
        physical
    };
    counted
        .into_iter()
        .filter_map(|name| {
            let bytes = |what: &str| -> Option<u64> {
                fs::read_to_string(at(name, "statistics").join(what))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            };
            Some((name.clone(), bytes("rx_bytes")?, bytes("tx_bytes")?))
        })
        .collect()
}

/// Whether there is hardware behind an adapter, and no other adapter that
/// counts its traffic already, as in some clouds' virtual machines.
pub fn is_physical(name: &str) -> bool {
    let hardware = |name: &std::ffi::OsStr| {
        Path::new("/sys/class/net")
            .join(name)
            .join("device")
            .exists()
    };
    let master = fs::read_link(Path::new("/sys/class/net").join(name).join("master"));
    hardware(name.as_ref()) && !master.is_ok_and(|m| m.file_name().is_some_and(hardware))
}

/// File systems on local disks. Not: those that are always full, such as a
/// snap's, those in memory, and those of other machines.
pub fn is_local(volume: &sysinfo::Disk) -> bool {
    const LOCAL: [&str; 17] = [
        "ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "jfs", "reiserfs", "bcachefs",
        "nilfs2", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk", "ufs",
    ];
    let kind = volume.file_system().to_string_lossy();
    let mount = volume.mount_point();
    // A container's root is laid over the host's disk.
    (LOCAL.contains(&&*kind) || (kind == "overlay" && mount == Path::new("/"))) && mount.is_dir()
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
    fn a_session_that_lasts_holds_nobody_up() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("9"), "USER=pat\nCLASS=user\nTYPE=x11\n").unwrap();
        let pipe = dir.path().join("9.ref");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        // Held open for as long as they are signed in.
        let held = fs::File::options().read(true).write(true).open(&pipe);
        let _held = held.unwrap();
        let (say, said) = std::sync::mpsc::channel();
        let path = dir.path().to_owned();
        std::thread::spawn(move || say.send(sessions_in(&path)));
        let found = said.recv_timeout(std::time::Duration::from_secs(10));
        let users: Vec<String> = found.unwrap().into_iter().map(|s| s.user).collect();
        assert_eq!(users, ["pat"]);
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
    fn proxmox_is_known_by_its_tools() {
        let root = tempfile::tempdir().unwrap();
        assert!(!is_proxmox(root.path()));
        for tool in ["usr/bin/pvesh", "usr/sbin/qm"] {
            let tool = root.path().join(tool);
            fs::create_dir_all(tool.parent().unwrap()).unwrap();
            assert!(!is_proxmox(root.path()));
            fs::write(tool, "").unwrap();
        }
        assert!(is_proxmox(root.path()));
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
