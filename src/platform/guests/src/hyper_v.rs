// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Hyper-V on Windows Server: asked of Windows' management service.

use std::collections::HashMap;

use wire::{Guest, guest};

use crate::tidy;

/// Of its objects, those with these fields. Several values in one field are
/// separated by a null character.
#[derive(Debug, Default)]
struct Answers {
    /// Name, ElementName, EnabledState, OnTimeInMilliseconds.
    systems: Vec<[String; 4]>,
    /// VirtualSystemIdentifier, VirtualSystemType, BIOSGUID.
    settings: Vec<[String; 3]>,
    /// InstanceID and VirtualQuantity, and the same in MiB.
    processors: Vec<[String; 2]>,
    memory_settings: Vec<[String; 2]>,
    /// SystemName, NumberOfBlocks, BlockSize: what those that run have now.
    memory: Vec<[String; 3]>,
    /// InstanceID, Address.
    adapters: Vec<[String; 2]>,
    /// InstanceID, ResourceSubType, HostResource.
    disks: Vec<[String; 3]>,
    /// SystemName, GuestIntrinsicExchangeItems.
    said: Vec<[String; 2]>,
}

/// The id of a virtual machine; the host itself is among them with its name.
fn is_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Whose settings one of "Microsoft:{id}\{more}" is. A checkpoint's have the
/// checkpoint's id.
fn owner(instance: &str) -> Option<String> {
    let id = instance.strip_prefix("Microsoft:")?.get(..36)?;
    is_id(id).then(|| id.to_ascii_uppercase())
}

fn state(enabled: &str) -> (guest::State, String) {
    let word = match enabled {
        "2" => return (guest::State::Running, String::new()),
        "3" => return (guest::State::Stopped, String::new()),
        "6" | "32769" => return (guest::State::Saved, String::new()),
        "9" | "32768" => return (guest::State::Paused, String::new()),
        "4" | "32774" => "Stopping",
        "10" | "32770" => "Starting",
        "32771" => "Taking a checkpoint",
        "32773" => "Saving",
        "32776" => "Pausing",
        "32777" => "Resuming",
        other => return (guest::State::Other, tidy(&format!("State {other}"))),
    };
    (guest::State::Other, word.to_owned())
}

/// The text of a property in one of the small XML documents that a guest's
/// integration services answer with.
fn property(xml: &str, name: &str) -> Option<String> {
    let (_, rest) = xml.split_once(&format!("NAME=\"{name}\""))?;
    let rest = rest.split_once("</PROPERTY>")?.0;
    let value = rest.split_once("<VALUE>")?.1.split_once("</VALUE>")?.0;
    let mut text = value.to_owned();
    for (code, letter) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(code, letter);
    }
    Some(text)
}

/// Only the name of its system, of all a guest says about itself.
fn os_name(items: &str) -> Option<String> {
    items
        .split('\0')
        .find(|item| property(item, "Name").as_deref() == Some("OSName"))
        .and_then(|item| property(item, "Data"))
        .map(|name| tidy(&name))
}

fn guests(answers: &Answers, size_of: impl Fn(&str) -> u64) -> Vec<Guest> {
    let number = |text: &str| text.parse::<u64>().unwrap_or(0);
    let mut found: HashMap<String, Guest> = HashMap::new();
    for [id, name, enabled, uptime] in &answers.systems {
        if !is_id(id) {
            continue;
        }
        let (state, state_word) = state(enabled);
        let guest = Guest {
            kind: guest::Kind::VirtualMachine.into(),
            id: id.to_ascii_lowercase(),
            name: tidy(name),
            state: state.into(),
            state_word,
            uptime_seconds: (state == guest::State::Running).then(|| number(uptime) / 1000),
            ..Guest::default()
        };
        found.insert(id.to_ascii_uppercase(), guest);
    }
    for [id, kind, uuid] in &answers.settings {
        if kind.ends_with(":Realized")
            && let Some(guest) = found.get_mut(&id.to_ascii_uppercase())
        {
            guest.system_uuid = uuid.trim_matches(['{', '}']).to_ascii_lowercase();
        }
    }
    for [instance, quantity] in &answers.processors {
        if let Some(guest) = owner(instance).and_then(|id| found.get_mut(&id)) {
            guest.processors = number(quantity).try_into().unwrap_or(0);
        }
    }
    for [instance, quantity] in &answers.memory_settings {
        if let Some(guest) = owner(instance).and_then(|id| found.get_mut(&id)) {
            guest.memory_bytes = number(quantity) << 20;
        }
    }
    let mut now: HashMap<String, u64> = HashMap::new();
    for [id, blocks, size] in &answers.memory {
        *now.entry(id.to_ascii_uppercase()).or_default() += number(blocks) * number(size);
    }
    for (id, bytes) in now {
        // With dynamic memory it is another amount than it starts with.
        if let Some(guest) = found.get_mut(&id).filter(|_| bytes > 0) {
            guest.memory_bytes = bytes;
        }
    }
    for [instance, address] in &answers.adapters {
        // One that never ran has no address yet.
        if address.len() == 12
            && address.bytes().any(|b| b != b'0')
            && let Some(guest) = owner(instance).and_then(|id| found.get_mut(&id))
        {
            guest.mac_addresses.push(address.to_ascii_lowercase());
        }
    }
    for [instance, kind, files] in &answers.disks {
        if kind == "Microsoft:Hyper-V:Virtual Hard Disk"
            && let Some(guest) = owner(instance).and_then(|id| found.get_mut(&id))
        {
            guest.storage_bytes += files
                .split('\0')
                .filter(|f| !f.is_empty())
                .map(&size_of)
                .sum::<u64>();
        }
    }
    for [id, items] in &answers.said {
        if let Some(guest) = found.get_mut(&id.to_ascii_uppercase()) {
            guest.os = os_name(items).unwrap_or_default();
        }
    }
    let mut all: Vec<Guest> = found.into_values().collect();
    for guest in &mut all {
        guest.mac_addresses.sort_unstable();
        guest.mac_addresses.dedup();
    }
    all.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    all
}

#[cfg(windows)]
pub struct HyperV;

#[cfg(windows)]
impl HyperV {
    fn ask<const N: usize>(class: &str, fields: [&str; N]) -> Result<Vec<[String; N]>, String> {
        service::wmi::ask(r"root\virtualization\v2", class, fields)
            .map_err(|e| format!("Hyper-V gave no answer about {class}: {e}"))
    }
}

#[cfg(windows)]
impl crate::Source for HyperV {
    fn glance(&mut self) -> Result<String, String> {
        let systems = Self::ask(
            "Msvm_ComputerSystem",
            ["Name", "ElementName", "EnabledState"],
        )?;
        let mut seen: Vec<String> = systems.iter().map(|s| s.join(" ")).collect();
        seen.sort_unstable();
        Ok(seen.join("\n"))
    }

    fn list(&mut self) -> Result<Vec<Guest>, String> {
        let settings = ["InstanceID", "VirtualQuantity"];
        let mut adapters = Vec::new();
        for class in ["Synthetic", "Emulated"] {
            let class = format!("Msvm_{class}EthernetPortSettingData");
            adapters.extend(Self::ask(&class, ["InstanceID", "Address"])?);
        }
        let answers = Answers {
            systems: Self::ask(
                "Msvm_ComputerSystem",
                [
                    "Name",
                    "ElementName",
                    "EnabledState",
                    "OnTimeInMilliseconds",
                ],
            )?,
            settings: Self::ask(
                "Msvm_VirtualSystemSettingData",
                ["VirtualSystemIdentifier", "VirtualSystemType", "BIOSGUID"],
            )?,
            processors: Self::ask("Msvm_ProcessorSettingData", settings)?,
            memory_settings: Self::ask("Msvm_MemorySettingData", settings)?,
            memory: Self::ask("Msvm_Memory", ["SystemName", "NumberOfBlocks", "BlockSize"])?,
            adapters,
            disks: Self::ask(
                "Msvm_StorageAllocationSettingData",
                ["InstanceID", "ResourceSubType", "HostResource"],
            )?,
            said: Self::ask(
                "Msvm_KvpExchangeComponent",
                ["SystemName", "GuestIntrinsicExchangeItems"],
            )?,
        };
        Ok(guests(&answers, |file| {
            service::os::virtual_disk_size(file).unwrap_or_else(|e| {
                // Not which: where a disk is stays on the host.
                tracing::warn!(error = %e, "a virtual disk does not tell its size");
                0
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "8E1B0F6C-6B1D-4B0B-9D5E-0A1B2C3D4E5F";
    const TWO: &str = "0F0E0D0C-0B0A-0908-0706-050403020100";
    const CHECKPOINT: &str = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";

    fn row<const N: usize>(fields: [&str; N]) -> [String; N] {
        fields.map(str::to_owned)
    }

    fn item(name: &str, data: &str) -> String {
        format!(
            "<INSTANCE CLASSNAME=\"Msvm_KvpExchangeDataItem\"><PROPERTY NAME=\"Caption\" \
             TYPE=\"string\"></PROPERTY><PROPERTY NAME=\"Data\" TYPE=\"string\"><VALUE>{data}\
             </VALUE></PROPERTY><PROPERTY NAME=\"Name\" TYPE=\"string\"><VALUE>{name}</VALUE>\
             </PROPERTY></INSTANCE>"
        )
    }

    /// In the form that Microsoft documents; the names are made up.
    #[test]
    fn what_hyper_v_answers_is_read() {
        let of = |id: &str, more: &str| format!("Microsoft:{id}\\{more}");
        let answers = Answers {
            systems: vec![
                row(["HOST-1", "HOST-1", "2", "0"]),
                row([ONE, "dc-1", "2", "61000"]),
                row([TWO, "old", "6", "0"]),
            ],
            settings: vec![
                row([ONE, "Microsoft:Hyper-V:Snapshot:Realized2", "{0}"]),
                row([
                    ONE,
                    "Microsoft:Hyper-V:System:Realized",
                    "{4C4C4544-0044-4810-8031-B4C04F4A4D32}",
                ]),
            ],
            processors: vec![
                row(["Microsoft:Definition\\B637F346\\Default", "1"]),
                row([&of(ONE, "b637f346\\0"), "4"]),
                row([&of(CHECKPOINT, "b637f346\\0"), "2"]),
            ],
            memory_settings: vec![
                row([&of(ONE, "4764334d"), "2048"]),
                row([&of(TWO, "4764334d"), "1024"]),
            ],
            memory: vec![
                row([ONE, "3000", "1048576"]),
                row(["HOST-1", "9000", "1048576"]),
            ],
            adapters: vec![
                row([&of(ONE, "x"), "00155D010203"]),
                row([&of(TWO, "x"), "000000000000"]),
            ],
            disks: vec![
                row([
                    &of(ONE, "83f8638b\\0\\0\\L"),
                    "Microsoft:Hyper-V:Virtual Hard Disk",
                    "C:\\VMs\\dc-1.vhdx",
                ]),
                row([
                    &of(ONE, "83f8638b\\0\\1\\L"),
                    "Microsoft:Hyper-V:Virtual CD/DVD Disk",
                    "C:\\ISO\\a.iso",
                ]),
            ],
            said: vec![row([
                ONE,
                &[
                    item("FullyQualifiedDomainName", "dc-1.example.test"),
                    item("OSName", "Windows Server 2025 R&amp;D"),
                ]
                .join("\0"),
            ])],
        };
        let list = guests(
            &answers,
            |file| if file.ends_with("vhdx") { 1 << 37 } else { 7 },
        );
        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            Guest {
                kind: guest::Kind::VirtualMachine.into(),
                id: ONE.to_lowercase(),
                name: "dc-1".into(),
                state: guest::State::Running.into(),
                state_word: String::new(),
                processors: 4,
                memory_bytes: 3000 << 20,
                memory_used_bytes: None,
                storage_bytes: 1 << 37,
                uptime_seconds: Some(61),
                os: "Windows Server 2025 R&D".into(),
                system_uuid: "4c4c4544-0044-4810-8031-b4c04f4a4d32".into(),
                mac_addresses: vec!["00155d010203".into()],
            }
        );
        assert_eq!(list[1].state(), guest::State::Saved);
        assert_eq!(list[1].memory_bytes, 1 << 30);
        assert!(list[1].mac_addresses.is_empty() && list[1].uptime_seconds.is_none());
    }

    #[test]
    fn states_on_the_way_are_said_in_words() {
        assert_eq!(state("32773"), (guest::State::Other, "Saving".into()));
        assert_eq!(state("5"), (guest::State::Other, "State 5".into()));
    }
}
