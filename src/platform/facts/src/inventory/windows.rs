// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows: from the firmware, the disks' drivers and the registry.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use service::{
    accounts::{Access, Role, ShareKind},
    pnp::Node,
    wmi,
};
use sysinfo::Product;
use windows_registry::{Key, LOCAL_MACHINE, USERS};
use wire::{
    Disk, GraphicsCard, Peripheral, Share, Software, Tpm, UserAccount, disk, peripheral::Kind,
    share, user_account,
};

use super::{Link, Machine, Sections, monitor_name, tidy};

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
        system_uuid: Product::uuid().unwrap_or_default(),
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

/// What the registry keeps of each adapter's network.
pub fn links() -> HashMap<String, Link> {
    const INTERFACES: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";
    let known = |a: service::os::Adapter| {
        let key = LOCAL_MACHINE.open(format!(r"{INTERFACES}\{}", a.id)).ok()?;
        let dhcp = key.get_u32("EnableDHCP").ok().map(|v| v != 0);
        let lent = dhcp == Some(true);
        let gateways = if lent {
            "DhcpDefaultGateway"
        } else {
            "DefaultGateway"
        };
        let address = |a: &String| !a.is_empty() && a != "0.0.0.0" && a != "255.255.255.255";
        let time = |name| key.get_u32(name).ok().filter(|t| *t > 0).map(i64::from);
        let link = Link {
            gateways: key
                .get_multi_string(gateways)
                .unwrap_or_default()
                .into_iter()
                .filter(address)
                .collect(),
            dhcp_enabled: dhcp,
            dhcp_server: key
                .get_string("DhcpServer")
                .ok()
                .filter(|a| lent && address(a))
                .unwrap_or_default(),
            lease: time("LeaseObtainedTime")
                .zip(time("LeaseTerminatesTime"))
                .filter(|_| lent),
        };
        Some((a.name, link))
    };
    service::os::adapters()
        .into_iter()
        .filter_map(known)
        .collect()
}

pub fn sections() -> Sections {
    Sections {
        tpm: tpm(),
        graphics_cards: graphics_cards(),
        peripherals: Some(peripherals(&service::pnp::attached())),
        user_accounts: service::accounts::accounts().map(|all| {
            all.into_iter()
                .map(|a| UserAccount {
                    name: a.name,
                    kind: match a.role {
                        Role::Administrator => user_account::Kind::Administrator,
                        Role::Standard => user_account::Kind::Standard,
                        Role::Guest => user_account::Kind::Guest,
                    }
                    .into(),
                    enabled: Some(a.enabled),
                    locked: Some(a.locked),
                })
                .collect()
        }),
        shares: service::accounts::shares().map(|all| {
            all.into_iter()
                .map(|s| Share {
                    access: access(
                        s.access.as_deref(),
                        s.administrative && s.kind == ShareKind::Folder,
                    ),
                    name: s.name,
                    caption: s.caption,
                    kind: match s.kind {
                        ShareKind::Folder => share::Kind::Folder,
                        ShareKind::Printer => share::Kind::Printer,
                        ShareKind::Device => share::Kind::Device,
                        ShareKind::Ipc => share::Kind::Ipc,
                    }
                    .into(),
                    administrative: s.administrative,
                    path: s.path,
                })
                .collect()
        }),
    }
}

fn tpm() -> Option<Tpm> {
    let found = wmi::ask(
        r"root\cimv2\Security\MicrosoftTpm",
        "Win32_Tpm",
        [
            "IsEnabled_InitialValue",
            "IsActivated_InitialValue",
            "IsOwned_InitialValue",
            "ManufacturerIdTxt",
            "ManufacturerVersion",
            "SpecVersion",
        ],
    )
    .ok()?;
    let Some(
        [
            enabled,
            activated,
            owned,
            manufacturer,
            version,
            specification,
        ],
    ) = found.into_iter().next()
    else {
        return Some(Tpm::default());
    };
    let is = |text: &str| text.parse().ok();
    Some(Tpm {
        present: true,
        enabled: is(&enabled),
        activated: is(&activated),
        owned: is(&owned),
        manufacturer,
        manufacturer_version: version,
        // "2.0, 0, 1.59": the version, its level and its revision.
        specification: specification
            .split(',')
            .next()
            .unwrap_or_default()
            .to_owned(),
    })
}

fn graphics_cards() -> Option<Vec<GraphicsCard>> {
    let found = wmi::ask(
        r"root\cimv2",
        "Win32_VideoController",
        [
            "Name",
            "CurrentHorizontalResolution",
            "CurrentVerticalResolution",
            "VideoProcessor",
            "Availability",
        ],
    )
    .ok()?;
    Some(
        found
            .into_iter()
            .map(
                |[name, width, height, processor, availability]| GraphicsCard {
                    name,
                    width: width.parse().unwrap_or(0),
                    height: height.parse().unwrap_or(0),
                    video_processor: processor,
                    availability: match availability.as_str() {
                        "3" => "Running",
                        "4" => "Warning",
                        "5" => "In test",
                        "7" => "Off",
                        "8" => "Offline",
                        "9" => "Off duty",
                        "10" => "Degraded",
                        "11" => "Not installed",
                        "12" => "Installation error",
                        "13" | "14" | "15" | "17" => "Saving power",
                        "16" => "Restarting",
                        "18" => "Paused",
                        "19" => "Not ready",
                        "20" => "Not configured",
                        "21" => "Quiet",
                        _ => "",
                    }
                    .to_owned(),
                },
            )
            .collect(),
    )
}

/// What people would call one device is a container of several nodes: a
/// headset is a USB device, an audio endpoint for each way and some buttons.
fn peripherals(nodes: &[Node]) -> Vec<Peripheral> {
    let mut containers: BTreeMap<[u8; 16], Vec<&Node>> = BTreeMap::new();
    for node in nodes.iter().filter(|n| n.container != [0; 16]) {
        containers.entry(node.container).or_default().push(node);
    }
    containers
        .values()
        .flat_map(|c| in_container(c))
        .map(|(kind, name, description)| Peripheral {
            kind: kind.into(),
            name,
            description,
        })
        .collect()
}

/// Its kind, name and description.
type Found = (Kind, String, String);

/// Whether it is no printer but a program that takes what is printed.
fn is_program(queue: &str) -> bool {
    const PROGRAMS: [&str; 6] = [
        "Root Print Queue",
        "Microsoft Print to PDF",
        "Microsoft XPS",
        "OneNote",
        "Send To OneNote",
        "Outpost",
    ];
    queue == "Fax" || PROGRAMS.iter().any(|p| queue.starts_with(p))
}

/// What the monitor says it is.
fn edid_name(id: &str) -> Option<String> {
    let edid = LOCAL_MACHINE
        .open(format!(
            r"SYSTEM\CurrentControlSet\Enum\{id}\Device Parameters"
        ))
        .and_then(|k| k.get_value("EDID"))
        .ok()?;
    monitor_name(&edid)
}

/// "Everyone: Read; Administrators: Full control".
fn access(list: Option<&[Access]>, administrative: bool) -> String {
    const MOST: usize = 10;
    let Some(list) = list else {
        // Windows keeps no list for these, and lets nobody else in.
        return if administrative { "Administrators" } else { "" }.to_owned();
    };
    let mut text = list
        .iter()
        .take(MOST)
        .map(|a| format!("{}: {}", tidy(&a.who), rights(a)))
        .collect::<Vec<_>>()
        .join("; ");
    if list.len() > MOST {
        text += &format!("; and {} more", list.len() - MOST);
    }
    text
}

fn rights(a: &Access) -> &'static str {
    // As the window for a folder's permissions names them.
    const FULL: u32 = 0x001f_01ff;
    const CHANGE: u32 = 0x0013_01bf;
    const READ: u32 = 0x0012_00a9;
    const GENERIC_ALL: u32 = 0x1000_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    let has = |all: u32| a.mask & all == all;
    match (a.allowed, a.mask) {
        (false, _) => "Denied",
        _ if has(FULL) || has(GENERIC_ALL) => "Full control",
        _ if has(CHANGE) || has(GENERIC_READ | GENERIC_WRITE) => "Change",
        _ if has(READ) || has(GENERIC_READ) => "Read",
        _ => "Special",
    }
}

fn in_container(nodes: &[&Node]) -> BTreeSet<Found> {
    let first = |found: Option<&&Node>, text: fn(&Node) -> &String| {
        found.map(|n| text(n).clone()).unwrap_or_default()
    };
    // The device as a whole, not one of its functions.
    let usb = nodes
        .iter()
        // Some functions, such as lights, are listed without a class.
        .find(|n| n.id.starts_with(r"USB\") && !n.id.contains("&MI_") && !n.class.is_empty());
    let paired = nodes
        .iter()
        .find(|n| n.id.starts_with(r"BTHENUM\DEV_") || n.id.starts_with(r"BTHLE\DEV_"));
    let whole = Some(first(usb, |n| &n.says))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| first(paired, |n| &n.name));
    let either = |a: &str, b: &str| if a.is_empty() { b } else { a }.to_owned();
    let mut found: BTreeSet<Found> = nodes
        .iter()
        .filter_map(|n| {
            let own = either(&n.name, &n.description);
            let (kind, name) = match n.class.as_str() {
                "Monitor" => (Kind::Monitor, edid_name(&n.id).unwrap_or(own)),
                "PrintQueue" if !is_program(&own) => (Kind::Printer, own),
                // These are all called alike.
                "Keyboard" => (Kind::Keyboard, either(&whole, &own)),
                "Mouse" => (Kind::Mouse, either(&whole, &own)),
                "Camera" | "Image" => (Kind::Camera, own),
                "AudioEndpoint" => (Kind::Audio, own),
                _ => return None,
            };
            Some((kind, name, n.description.clone()))
        })
        .collect();
    if let (true, Some(usb)) = (found.is_empty(), usb)
        && !usb.description.contains("Hub")
    {
        let name = either(&whole, &either(&usb.name, &usb.description));
        found.insert((Kind::Usb, name, usb.description.clone()));
    }
    found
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

    fn node(container: u8, id: &str, class: &str, name: &str, says: &str) -> Node {
        Node {
            id: id.into(),
            class: class.into(),
            description: format!("{class} device"),
            name: name.into(),
            says: says.into(),
            container: [container; 16],
        }
    }

    #[test]
    fn devices_are_one_each_by_what_they_do() {
        let nodes = [
            node(1, r"USB\VID_1&PID_2\5", "USB", "", "Fast Mouse"),
            node(1, r"USB\VID_1&PID_2&MI_00\6", "HIDClass", "", "Fast Mouse"),
            node(1, r"HID\VID_1&PID_2&COL01\7", "Mouse", "", ""),
            node(1, r"HID\VID_1&PID_2&COL02\8", "Mouse", "", ""),
            node(2, r"BTHENUM\DEV_AA\1", "Bluetooth", "Headphones 7", ""),
            node(
                2,
                r"SWD\MMDEVAPI\1",
                "AudioEndpoint",
                "Headphones (Headphones 7)",
                "",
            ),
            node(6, r"USB\VID_5&PID_6&LAMPARRAY\1", "", "", "Lights"),
            node(3, r"USB\VID_3&PID_4\1", "SecurityDevices", "", "Key"),
            node(
                4,
                r"SWD\PRINTENUM\1",
                "PrintQueue",
                "Microsoft Print to PDF",
                "",
            ),
            node(5, r"SWD\PRINTENUM\2", "PrintQueue", "Front Desk", ""),
            node(0, r"SWD\MMDEVAPI\2", "AudioEndpoint", "Nowhere", ""),
        ];
        let found: Vec<_> = peripherals(&nodes)
            .into_iter()
            .map(|p| (p.kind(), p.name))
            .collect();
        assert_eq!(
            found,
            [
                (Kind::Mouse, "Fast Mouse".to_owned()),
                (Kind::Audio, "Headphones (Headphones 7)".to_owned()),
                (Kind::Usb, "Key".to_owned()),
                (Kind::Printer, "Front Desk".to_owned()),
            ]
        );
    }

    #[test]
    fn who_may_use_a_share_is_said_in_short() {
        let entry = |who: &str, allowed, mask| Access {
            who: who.into(),
            allowed,
            mask,
        };
        let list = [
            entry("Guests", false, 0x001f_01ff),
            entry("Everyone", true, 0x0012_00a9),
            entry("Staff", true, 0x0013_01bf),
            entry("Administrators", true, 0x001f_01ff),
            entry("Backup", true, 1),
        ];
        assert_eq!(
            access(Some(&list), false),
            "Guests: Denied; Everyone: Read; Staff: Change; Administrators: Full control; \
             Backup: Special"
        );
        assert_eq!(access(None, true), "Administrators");
        assert_eq!(access(None, false), "");
        assert!(access(Some(&vec![list[1].clone(); 13]), false).ends_with("; and 3 more"));
    }

    #[test]
    fn install_dates_are_read() {
        assert_eq!(install_date("20260304"), "2026-03-04");
        assert_eq!(install_date("3/4/2026"), "");
        assert_eq!(install_date("20261399"), "");
        assert_eq!(install_date(""), "");
    }
}
