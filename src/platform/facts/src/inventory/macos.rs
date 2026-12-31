// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! macOS: from its own tools, which answer with property lists.

use std::{collections::HashMap, fs, io::Cursor, path::Path, process::Command};

use plist::{Dictionary, Value};
use wire::{
    Disk, GraphicsCard, Peripheral, Share, Software, UserAccount, disk, peripheral::Kind, share,
    user_account,
};

use super::{Link, Machine, Sections, date};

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
        system_uuid: crate::platform::machine_id().unwrap_or_default(),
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

/// What a program says, as text.
fn say(program: &str, arguments: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What DHCP told each adapter. When a lease began is not kept.
pub fn links() -> HashMap<String, Link> {
    adapters()
        .into_iter()
        .map(|(name, _)| {
            // Fails for one that did not ask a DHCP server.
            let packet = say("/usr/sbin/ipconfig", &["getpacket", &name]).unwrap_or_default();
            let link = link(&packet);
            (name, link)
        })
        .collect()
}

/// "server_identifier (ip): 192.0.2.1" and "router (ip_mult): {192.0.2.1}".
fn link(packet: &str) -> Link {
    let field = |name: &str| {
        packet
            .lines()
            .find_map(|l| l.strip_prefix(name)?.split_once("): "))
            .map(|(_, value)| value.trim_matches(['{', '}', ' ']))
            .unwrap_or_default()
    };
    Link {
        gateways: field("router (")
            .split(", ")
            .filter(|g| !g.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        dhcp_enabled: Some(!packet.trim().is_empty()),
        dhcp_server: field("server_identifier (").to_owned(),
        lease: None,
    }
}

/// A Mac has no TPM: what it has in its place is not one.
pub fn sections() -> Sections {
    let answer = ask(
        "/usr/sbin/system_profiler",
        &[
            "-xml",
            "SPDisplaysDataType",
            "SPUSBDataType",
            "SPCameraDataType",
            "SPPrintersDataType",
        ],
    );
    let parts: Vec<&Dictionary> = answer
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_dictionary)
        .collect();
    let part = |name: &str| {
        parts
            .iter()
            .filter(|p| text(p, "_dataType") == name)
            .flat_map(|p| items(p, "_items"))
            .collect::<Vec<_>>()
    };
    let displays = part("SPDisplaysDataType");
    let mut peripherals = Vec::new();
    for screen in displays.iter().flat_map(|c| items(c, "spdisplays_ndrvs")) {
        if text(screen, "spdisplays_connection_type") != "spdisplays_internal" {
            peripherals.push(peripheral(Kind::Monitor, screen, ""));
        }
    }
    for camera in part("SPCameraDataType") {
        peripherals.push(peripheral(Kind::Camera, camera, "spcamera_model-id"));
    }
    for printer in part("SPPrintersDataType") {
        peripherals.push(peripheral(Kind::Printer, printer, "ppd"));
    }
    for bus in part("SPUSBDataType") {
        plugged_in(bus, &mut peripherals);
    }
    Sections {
        tpm: None,
        graphics_cards: answer
            .is_some()
            .then(|| displays.iter().map(|c| graphics_card(c)).collect()),
        peripherals: answer.is_some().then_some(peripherals),
        user_accounts: accounts(),
        shares: say("/usr/sbin/sharing", &["-l"]).map(|t| shares(&t)),
    }
}

fn items<'a>(of: &'a Dictionary, key: &str) -> impl Iterator<Item = &'a Dictionary> {
    of.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_dictionary)
}

fn peripheral(kind: Kind, of: &Dictionary, description: &str) -> Peripheral {
    Peripheral {
        kind: kind.into(),
        name: text(of, "_name"),
        description: text(of, description),
    }
}

fn graphics_card(card: &Dictionary) -> GraphicsCard {
    let main = items(card, "spdisplays_ndrvs")
        .find(|s| text(s, "spdisplays_main") == "spdisplays_yes")
        .or_else(|| items(card, "spdisplays_ndrvs").next());
    let (width, height) = main
        .map(|s| size(&text(s, "_spdisplays_pixels")))
        .unwrap_or_default();
    GraphicsCard {
        name: text(card, "sppci_model"),
        width,
        height,
        video_processor: String::new(),
        availability: String::new(),
    }
}

/// "3456 x 2234".
fn size(text: &str) -> (u32, u32) {
    let mut numbers = text.split(" x ").map(|n| n.trim().parse().unwrap_or(0));
    (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0))
}

/// What hangs on this one, and on that in turn.
fn plugged_in(hub: &Dictionary, found: &mut Vec<Peripheral>) {
    for device in items(hub, "_items") {
        let inside = text(device, "Built-in_Device") == "Yes";
        let name = text(device, "_name");
        if !inside && !name.to_lowercase().contains("hub") {
            let low = name.to_lowercase();
            let kind = if low.contains("keyboard") {
                Kind::Keyboard
            } else if low.contains("mouse") {
                Kind::Mouse
            } else {
                Kind::Usb
            };
            found.push(peripheral(kind, device, "manufacturer"));
        }
        plugged_in(device, found);
    }
}

/// People's accounts, and who of them may manage the Mac.
fn accounts() -> Option<Vec<UserAccount>> {
    let list = say("/usr/bin/dscl", &[".", "-list", "/Users", "UniqueID"])?;
    let admins = say(
        "/usr/bin/dscl",
        &[".", "-read", "/Groups/admin", "GroupMembership"],
    )
    .unwrap_or_default();
    Some(read_accounts(&list, &admins))
}

/// "ada    501" for each, and "GroupMembership: root ada".
fn read_accounts(list: &str, admins: &str) -> Vec<UserAccount> {
    let admins: Vec<_> = admins.split_whitespace().skip(1).collect();
    list.lines()
        .filter_map(|l| {
            let mut fields = l.split_whitespace();
            let (name, id) = (fields.next()?, fields.next()?.parse::<i64>().ok()?);
            // The others are the system's, and 201 is the guest.
            (id >= 500 || id == 201).then(|| UserAccount {
                name: name.to_owned(),
                kind: if id == 201 {
                    user_account::Kind::Guest
                } else if admins.contains(&name) {
                    user_account::Kind::Administrator
                } else {
                    user_account::Kind::Standard
                }
                .into(),
                // Kept beside what is known of the password, which is left alone.
                enabled: None,
                locked: None,
            })
        })
        .collect()
}

/// "name:" and "path:" of each, then how it is shared, over SMB for one.
fn shares(text: &str) -> Vec<Share> {
    let mut found: Vec<Share> = Vec::new();
    for l in text.lines() {
        let Some((key, value)) = l.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match (key, key.trim()) {
            ("name", _) => found.push(Share {
                name: value.to_owned(),
                kind: share::Kind::Folder.into(),
                access: "Users".to_owned(),
                ..Share::default()
            }),
            ("path", _) => {
                if let Some(s) = found.last_mut() {
                    value.clone_into(&mut s.path);
                }
            }
            (_, "guest access") if value.starts_with('1') => {
                if let Some(s) = found.last_mut() {
                    "Everyone".clone_into(&mut s.access);
                }
            }
            _ => {}
        }
    }
    found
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_dhcp_said_is_read() {
        let packet = "op = BOOTREPLY\nserver_identifier (ip): 192.0.2.1\n\
                      lease_time (uint32): 0x15180\nrouter (ip_mult): {192.0.2.1, 192.0.2.2}\n";
        let found = link(packet);
        assert_eq!(found.gateways, ["192.0.2.1", "192.0.2.2"]);
        assert_eq!(
            (&*found.dhcp_server, found.dhcp_enabled),
            ("192.0.2.1", Some(true))
        );
        assert_eq!(link("").dhcp_enabled, Some(false));
    }

    #[test]
    fn accounts_are_peoples() {
        let found = read_accounts(
            "_www   70\nGuest  201\nada    501\nbob  502\nnobody -2\nroot 0\n",
            "GroupMembership: root ada\n",
        );
        let seen: Vec<_> = found.iter().map(|a| (&*a.name, a.kind())).collect();
        use user_account::Kind::{Administrator, Guest, Standard};
        assert_eq!(
            seen,
            [("Guest", Guest), ("ada", Administrator), ("bob", Standard)]
        );
    }

    #[test]
    fn shared_folders_are_read() {
        let found = shares(
            "\t\tList of Share Points\nname:\t\tAda's Public Folder\npath:\t\t/Users/ada/Public\n\
             \tsmb:\t{\n\t\t\tname:\t\tAda's Public Folder\n\t\t\tshared:\t\t1\n\
             \t\t\tguest access:\t1\n\t\t}\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(
            (&*found[0].path, &*found[0].access),
            ("/Users/ada/Public", "Everyone")
        );
    }
}
