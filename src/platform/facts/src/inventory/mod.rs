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
use wire::{
    Adapter, GraphicsCard, GraphicsCards, Hardware, Lease, MAX_PART_BYTES, Message, Peripheral,
    Peripherals, Section, Share, Shares, Software, Tpm, UserAccount, UserAccounts, Volume,
};

use crate::measure;

/// What `platform` finds out by itself. What it cannot is empty.
#[derive(Default)]
struct Machine {
    manufacturer: String,
    model: String,
    serial_number: String,
    firmware_version: String,
    system_uuid: String,
    /// 0: what the system can use will do.
    memory_bytes: u64,
    disks: Vec<wire::Disk>,
}

/// What only some systems have or tell. `None` for what this one does not.
#[derive(Default)]
struct Sections {
    tpm: Option<Tpm>,
    graphics_cards: Option<Vec<GraphicsCard>>,
    peripherals: Option<Vec<Peripheral>>,
    user_accounts: Option<Vec<UserAccount>>,
    shares: Option<Vec<Share>>,
}

/// How an adapter got onto its network.
#[derive(Default)]
struct Link {
    gateways: Vec<String>,
    dhcp_enabled: Option<bool>,
    dhcp_server: String,
    /// Of the address: from when and until when, in seconds since 1970.
    lease: Option<(i64, i64)>,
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
    let (adapters, leases) = adapters();
    let mut hardware = Hardware {
        manufacturer: known(&machine.manufacturer),
        model: known(&machine.model),
        serial_number: known(&machine.serial_number),
        firmware_version: known(&machine.firmware_version),
        system_uuid: known(&machine.system_uuid).to_ascii_lowercase(),
        memory_bytes: machine.memory_bytes,
        disks: machine.disks,
        volumes: volumes(),
        adapters,
        leases,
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
    add(&mut hardware, platform::sections());
    fit(&mut hardware);
    hardware
}

/// In the same order every time, with nothing but text in the texts.
fn add(hardware: &mut Hardware, found: Sections) {
    let mut missing = |section: Section| hardware.not_available.push(section.into());
    match found.tpm {
        Some(tpm) => {
            hardware.tpm = Some(Tpm {
                manufacturer: tidy(maker(&tpm.manufacturer)),
                manufacturer_version: tidy(&tpm.manufacturer_version),
                specification: tidy(&tpm.specification),
                ..tpm
            });
        }
        None => missing(Section::Tpm),
    }
    match found.graphics_cards {
        Some(mut items) => {
            for i in &mut items {
                i.name = tidy(&i.name);
                i.video_processor = tidy(&i.video_processor);
            }
            items.sort_by(|a, b| a.name.cmp(&b.name));
            hardware.graphics_cards = Some(GraphicsCards { items });
        }
        None => missing(Section::GraphicsCards),
    }
    match found.peripherals {
        Some(mut items) => {
            for i in &mut items {
                i.name = tidy(&i.name);
                i.description = tidy(&i.description);
            }
            items.retain(|i| !i.name.is_empty());
            items.sort_by(|a, b| {
                (a.kind, &a.name, &a.description).cmp(&(b.kind, &b.name, &b.description))
            });
            hardware.peripherals = Some(Peripherals { items });
        }
        None => missing(Section::Peripherals),
    }
    match found.user_accounts {
        Some(mut items) => {
            items.sort_by(|a, b| a.name.cmp(&b.name));
            hardware.user_accounts = Some(UserAccounts { items });
        }
        None => missing(Section::UserAccounts),
    }
    match found.shares {
        Some(mut items) => {
            for i in &mut items {
                i.caption = tidy(&i.caption);
            }
            items.sort_by(|a, b| a.name.cmp(&b.name));
            hardware.shares = Some(Shares { items });
        }
        None => missing(Section::Shares),
    }
}

/// Leaves out the end of what is far longer than anywhere, so that all of it
/// goes in one message.
fn fit(hardware: &mut Hardware) {
    while hardware.encoded_len() > MAX_PART_BYTES {
        let mut lists: Vec<(usize, Box<dyn FnMut() + '_>)> = Vec::new();
        macro_rules! list {
            ($section:ident) => {
                if let Some(s) = &mut hardware.$section {
                    let halved = s.items.len() / 2;
                    lists.push((s.encoded_len(), Box::new(move || s.items.truncate(halved))));
                }
            };
        }
        list!(peripherals);
        list!(user_accounts);
        list!(shares);
        match lists.iter_mut().max_by_key(|(bytes, _)| *bytes) {
            // The rest was never this long.
            None | Some((0..=2, _)) => return,
            Some((_, halve)) => halve(),
        }
    }
}

/// Who a TPM's four letters stand for.
fn maker(id: &str) -> &str {
    match id.trim_matches(['\0', ' ']) {
        "AMD" => "AMD",
        "ATML" => "Atmel",
        "BRCM" => "Broadcom",
        "GOOG" => "Google",
        "IBM" => "IBM",
        "IFX" => "Infineon",
        "INTC" => "Intel",
        "MSFT" => "Microsoft",
        "NTC" => "Nuvoton",
        "QCOM" => "Qualcomm",
        "STM" => "STMicroelectronics",
        "VMW" => "VMware",
        other => other,
    }
}

/// The name in what a monitor says of itself (its EDID).
#[cfg(not(target_os = "macos"))]
fn monitor_name(edid: &[u8]) -> Option<String> {
    const NAME: [u8; 5] = [0, 0, 0, 0xfc, 0];
    let name = edid
        .get(54..126)?
        .as_chunks::<18>()
        .0
        .iter()
        .find_map(|d| d.strip_prefix(&NAME))?;
    let end = name.iter().position(|b| *b == b'\n').unwrap_or(name.len());
    Some(tidy(&String::from_utf8_lossy(&name[..end]))).filter(|n| !n.is_empty())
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
fn adapters() -> (Vec<Adapter>, Vec<Lease>) {
    let networks = Networks::new_with_refreshed_list().ok();
    let addresses = |name: &str| {
        let mut found: Vec<_> = networks
            .iter()
            .flat_map(|all| all.iter())
            .filter(|(n, _)| *n == name)
            .flat_map(|(_, n)| n.ip_networks())
            .map(|ip| (ip.addr, ip.prefix))
            .filter(|(ip, _)| match ip {
                std::net::IpAddr::V4(ip) => !ip.is_link_local(),
                std::net::IpAddr::V6(ip) => !ip.is_unicast_link_local(),
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    let mut links = platform::links();
    let mut leases = Vec::new();
    let mut adapters: Vec<Adapter> = platform::adapters()
        .into_iter()
        .map(|(name, hardware_address)| {
            let addresses = addresses(&name);
            let mut link = links.remove(&name).unwrap_or_default();
            if addresses.is_empty() {
                // What is kept from the last time it was connected.
                link = Link {
                    dhcp_enabled: link.dhcp_enabled,
                    ..Link::default()
                };
            }
            if let Some((obtained, expires)) = link.lease {
                leases.push(Lease {
                    adapter: name.clone(),
                    obtained,
                    expires,
                });
            }
            Adapter {
                ip_addresses: addresses.iter().map(|(ip, _)| ip.to_string()).collect(),
                subnets: addresses.iter().map(|(ip, n)| subnet(ip, *n)).collect(),
                name,
                hardware_address,
                gateways: link.gateways,
                dhcp_enabled: link.dhcp_enabled,
                dhcp_server: link.dhcp_server,
            }
        })
        .collect();
    adapters.sort_by(|a, b| a.name.cmp(&b.name));
    leases.sort_by(|a, b| a.adapter.cmp(&b.adapter));
    (adapters, leases)
}

/// As people write it: "255.255.255.0", or "/64".
fn subnet(ip: &std::net::IpAddr, prefix: u8) -> String {
    match ip {
        std::net::IpAddr::V4(_) => {
            let bits = u32::MAX.checked_shl(32 - u32::from(prefix.min(32)));
            std::net::Ipv4Addr::from(bits.unwrap_or(0)).to_string()
        }
        std::net::IpAddr::V6(_) => format!("/{prefix}"),
    }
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
        // Everything is either there or said not to be.
        let there = [
            hardware.tpm.is_some(),
            hardware.graphics_cards.is_some(),
            hardware.peripherals.is_some(),
            hardware.user_accounts.is_some(),
            hardware.shares.is_some(),
        ];
        let there = there.iter().filter(|t| **t).count();
        assert_eq!(there + hardware.not_available.len(), 5);
        for a in &hardware.adapters {
            assert_eq!(a.ip_addresses.len(), a.subnets.len(), "{a:?}");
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

    #[test]
    fn subnets_are_as_people_write_them() {
        let mask = |ip: &str, n| subnet(&ip.parse().unwrap(), n);
        assert_eq!(mask("192.0.2.1", 24), "255.255.255.0");
        assert_eq!(mask("192.0.2.1", 32), "255.255.255.255");
        assert_eq!(mask("192.0.2.1", 0), "0.0.0.0");
        assert_eq!(mask("2001:db8::1", 64), "/64");
    }

    #[test]
    fn far_too_much_is_cut_to_one_message() {
        let mut hardware = Hardware {
            model: "R650".into(),
            shares: Some(Shares {
                items: vec![
                    Share {
                        name: "x".repeat(80),
                        path: "y".repeat(200),
                        ..Share::default()
                    };
                    5000
                ],
            }),
            peripherals: Some(Peripherals {
                items: vec![Peripheral {
                    name: "Keyboard".into(),
                    ..Peripheral::default()
                }],
            }),
            ..Hardware::default()
        };
        fit(&mut hardware);
        assert!(hardware.encoded_len() <= MAX_PART_BYTES);
        assert!(hardware.shares.is_some_and(|s| s.items.len() > 30));
        assert!(hardware.peripherals.is_some_and(|p| p.items.len() == 1));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn monitors_say_their_name() {
        let mut edid = [0u8; 128];
        edid[72..90].copy_from_slice(b"\0\0\0\xfc\0U2723QE\n     ");
        assert_eq!(monitor_name(&edid).as_deref(), Some("U2723QE"));
        assert_eq!(monitor_name(&edid[..60]), None);
        assert_eq!(monitor_name(&[0; 128]), None);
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
