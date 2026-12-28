// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! macOS: from its own tools, which answer with property lists.

use std::{fs, io::Cursor, path::Path, process::Command};

use plist::{Dictionary, Value};
use wire::{Disk, Software, disk};

use super::{Machine, date};

fn ask(program: &str, arguments: &[&str]) -> Option<Value> {
    let out = Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    Value::from_reader(Cursor::new(out.stdout)).ok()
}

fn text(of: &Dictionary, key: &str) -> String {
    of.get(key)
        .and_then(Value::as_string)
        .unwrap_or_default()
        .to_owned()
}

pub fn machine() -> Machine {
    let mut machine = Machine {
        manufacturer: "Apple Inc.".to_owned(),
        disks: disks(),
        ..Machine::default()
    };
    let answer = ask("/usr/sbin/system_profiler", &["-xml", "SPHardwareDataType"]);
    let about = answer.as_ref().and_then(|a| {
        a.as_array()?
            .first()?
            .as_dictionary()?
            .get("_items")?
            .as_array()?
            .first()?
            .as_dictionary()
    });
    if let Some(about) = about {
        // "MacBook Pro" and "Mac15,3".
        let (name, model) = (text(about, "machine_name"), text(about, "machine_model"));
        machine.model = match (name.is_empty(), model.is_empty()) {
            (false, false) => format!("{name} ({model})"),
            _ => name + &model,
        };
        machine.serial_number = text(about, "serial_number");
        machine.firmware_version = text(about, "boot_rom_version");
    }
    machine
}

/// The physical ones that stay in place.
fn disks() -> Vec<Disk> {
    let Some(list) = ask("/usr/sbin/diskutil", &["list", "-plist", "physical"]) else {
        return Vec::new();
    };
    let names = list
        .as_dictionary()
        .and_then(|l| l.get("WholeDisks")?.as_array())
        .cloned()
        .unwrap_or_default();
    names
        .iter()
        .filter_map(|name| {
            let about = ask("/usr/sbin/diskutil", &["info", "-plist", name.as_string()?])?;
            let about = about.as_dictionary()?;
            let is = |key: &str| about.get(key).and_then(Value::as_boolean);
            if is("RemovableMedia") == Some(true) || is("Ejectable") == Some(true) {
                return None;
            }
            Some(Disk {
                model: text(about, "MediaName"),
                size_bytes: about
                    .get("TotalSize")
                    .and_then(Value::as_unsigned_integer)?,
                kind: match is("SolidState") {
                    Some(true) => disk::Kind::Ssd,
                    Some(false) => disk::Kind::HardDisk,
                    None => disk::Kind::Unspecified,
                }
                .into(),
            })
        })
        .collect()
}

/// The physical network adapters with their hardware addresses.
pub fn adapters() -> Vec<(String, String)> {
    let Ok(networks) = sysinfo::Networks::new_with_refreshed_list() else {
        return Vec::new();
    };
    networks
        .iter()
        .map(|(name, n)| (name.to_string_lossy().into_owned(), n.mac_address()))
        .filter(|(name, _)| crate::platform::is_physical(name))
        .map(|(name, address)| (name, address.to_string()))
        .collect()
}

/// The applications in `/Applications`, and in folders there.
pub fn software() -> Vec<Software> {
    let mut found = Vec::new();
    look_in(Path::new("/Applications"), true, &mut found);
    found
}

fn look_in(directory: &Path, folders: bool, found: &mut Vec<Software>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "app") {
            found.extend(application(&path));
        } else if folders && path.is_dir() {
            look_in(&path, false, found);
        }
    }
}

fn application(path: &Path) -> Option<Software> {
    let about = Value::from_file(path.join("Contents/Info.plist")).ok();
    let about = about.as_ref().and_then(Value::as_dictionary);
    let field = |key: &str| about.map(|a| text(a, key)).unwrap_or_default();
    let version = field("CFBundleShortVersionString");
    Some(Software {
        // What the Finder shows.
        name: path.file_stem()?.to_string_lossy().into_owned(),
        version: if version.is_empty() {
            field("CFBundleVersion")
        } else {
            version
        },
        // Nowhere stated in words.
        publisher: String::new(),
        installed_on: fs::metadata(path)
            .and_then(|m| m.created())
            .map(date)
            .unwrap_or_default(),
    })
}
