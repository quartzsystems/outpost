// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Linux: from the kernel's files and the package database.

use std::{fs, path::Path};

use wire::{Disk, Software, disk};

use super::{Machine, date, date_of};

fn line(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path)
        .map(|t| t.trim_matches(['\0', '\n', ' ']).to_owned())
        .unwrap_or_default()
}

pub fn machine() -> Machine {
    let dmi = |name: &str| line(format!("/sys/class/dmi/id/{name}"));
    let mut machine = Machine {
        manufacturer: dmi("sys_vendor"),
        model: dmi("product_name"),
        serial_number: dmi("product_serial"),
        firmware_version: dmi("bios_version"),
        memory_bytes: memory(),
        disks: disks(),
    };
    if machine.model.is_empty() {
        // Boards without such firmware.
        machine.model = line("/sys/firmware/devicetree/base/model");
        machine.serial_number = line("/sys/firmware/devicetree/base/serial-number");
    }
    machine
}

/// The memory the kernel was given, its own part included.
fn memory() -> u64 {
    let base = Path::new("/sys/devices/system/memory");
    let block = u64::from_str_radix(&line(base.join("block_size_bytes")), 16).unwrap_or(0);
    let Ok(dir) = fs::read_dir(base) else {
        return 0;
    };
    let online = dir
        .flatten()
        .filter(|e| line(e.path().join("state")) == "online")
        .count();
    block.saturating_mul(online as u64)
}

fn disks() -> Vec<Disk> {
    let Ok(dir) = fs::read_dir("/sys/block") else {
        return Vec::new();
    };
    let mut found: Vec<_> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let at = e.path();
            // Not those made of others, optical drives, or cards and sticks.
            let made_up = ["loop", "ram", "zram", "sr", "fd", "nbd", "dm-", "md"];
            if made_up.iter().any(|p| name.starts_with(p))
                || !at.join("device").exists()
                || line(at.join("removable")) == "1"
            {
                return None;
            }
            let sectors: u64 = line(at.join("size")).parse().ok()?;
            let kind = match line(at.join("queue/rotational")).as_str() {
                "0" => disk::Kind::Ssd,
                "1" => disk::Kind::HardDisk,
                _ => disk::Kind::Unspecified,
            };
            (sectors > 0).then(|| {
                let disk = Disk {
                    model: line(at.join("device/model")),
                    // Always counted in units of this size.
                    size_bytes: sectors * 512,
                    kind: kind.into(),
                };
                (name, disk)
            })
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().map(|(_, disk)| disk).collect()
}

/// The physical network adapters with their hardware addresses.
pub fn adapters() -> Vec<(String, String)> {
    crate::platform::traffic()
        .into_iter()
        .map(|(name, ..)| {
            let address = line(Path::new("/sys/class/net").join(&name).join("address"));
            (name, address)
        })
        .collect()
}

pub fn software() -> Vec<Software> {
    match fs::read("/var/lib/dpkg/status") {
        Ok(status) if !status.is_empty() => dpkg(&String::from_utf8_lossy(&status), |name| {
            fs::metadata(format!("/var/lib/dpkg/info/{name}.list"))
                .and_then(|m| m.modified())
                .map(date)
                .ok()
        }),
        _ => rpm(),
    }
}

/// The packages in dpkg's `status` file. `listed` is the date of a package's
/// list of files, which is made when it is installed.
fn dpkg(status: &str, listed: impl Fn(&str) -> Option<String>) -> Vec<Software> {
    status
        .split("\n\n")
        .filter_map(|package| {
            let field = |name: &str| {
                package
                    .lines()
                    .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
                    .unwrap_or_default()
                    .trim()
            };
            if !field("Status").ends_with(" installed") {
                return None;
            }
            let name = field("Package");
            let maintainer = field("Maintainer");
            Some(Software {
                name: name.to_owned(),
                version: field("Version").to_owned(),
                publisher: maintainer
                    .split_once(" <")
                    .map_or(maintainer, |(name, _)| name)
                    .trim_matches('"')
                    .to_owned(),
                installed_on: listed(name)
                    .or_else(|| listed(&format!("{name}:{}", field("Architecture"))))
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// The database has had several formats; only rpm itself reads them all.
fn rpm() -> Vec<Software> {
    const FORMAT: &str = r"%{NAME}\t%{VERSION}-%{RELEASE}\t%{VENDOR}\t%{INSTALLTIME}\n";
    std::process::Command::new("rpm")
        .args(["-qa", "--queryformat", FORMAT])
        .stdin(std::process::Stdio::null())
        .output()
        .map(|out| read_rpm(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

fn read_rpm(text: &str) -> Vec<Software> {
    text.lines()
        .filter_map(|l| {
            let mut fields = l.split('\t').map(|f| if f == "(none)" { "" } else { f });
            let name = fields.next()?;
            // Keys that packages are checked with, not programs.
            if name == "gpg-pubkey" {
                return None;
            }
            Some(Software {
                name: name.to_owned(),
                version: fields.next()?.to_owned(),
                publisher: fields.next()?.to_owned(),
                installed_on: date_of(fields.next()?.trim().parse().unwrap_or(0)),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpkg_status_is_read() {
        let status = "Package: bash\nStatus: install ok installed\nArchitecture: amd64\n\
                      Maintainer: Matthias Klose <doko@debian.org>\nVersion: 5.2.37-2\n\
                      Description: GNU shell\n Version: not this\n\n\
                      Package: old\nStatus: deinstall ok config-files\nVersion: 1\n\n\
                      Package: libc6\nStatus: hold ok installed\nArchitecture: amd64\nVersion: 2\n";
        let found = dpkg(status, |name| {
            (name == "bash" || name == "libc6:amd64").then(|| "2026-01-02".to_owned())
        });
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0],
            Software {
                name: "bash".into(),
                version: "5.2.37-2".into(),
                publisher: "Matthias Klose".into(),
                installed_on: "2026-01-02".into(),
            }
        );
        assert_eq!(found[1].installed_on, "2026-01-02");
    }

    #[test]
    fn rpm_output_is_read() {
        let text = "bash\t5.1.8-9.el9\tAlmaLinux\t1700000000\n\
                    gpg-pubkey\t1-2\t(none)\t1\nlocal\t1-1\t(none)\t(none)\n";
        let found = read_rpm(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].version, "5.1.8-9.el9");
        assert_eq!(found[0].installed_on, "2023-11-14");
        assert_eq!((&*found[1].publisher, &*found[1].installed_on), ("", ""));
    }
}
