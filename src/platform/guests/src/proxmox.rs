// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Proxmox VE: its own command-line tools for the list, and the files of its
//! cluster file system for what they leave out and for what has changed.

#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;
use wire::{Guest, guest};

use crate::{Source, tidy};

/// Virtual machines whose guest agent is asked in one look: each takes the
/// tool nearly half a second of a processor.
const ASKED_AT_ONCE: usize = 1;
/// One without an answer is asked again after 1, 2, 4 and so on looks, and at
/// last after this many: a day. Many have none, though their settings say so.
const LONGEST_WAIT: u32 = 2 * 60 * 24;

/// Runs a tool with arguments, for what it prints.
type Run = fn(&Path, &[&str]) -> Result<String, String>;

pub struct Proxmox {
    root: PathBuf,
    /// This one's name in the cluster.
    node: String,
    run: Run,
    asked: HashMap<String, Asked>,
}

/// What a virtual machine's guest agent was asked.
struct Asked {
    /// Of the process that it is: another one after each start.
    pid: u64,
    os: Option<String>,
    answered: bool,
    tries: u32,
    wait: u32,
}

impl Proxmox {
    #[cfg(target_os = "linux")]
    pub fn here() -> Self {
        // "nodes/pve1".
        let node = fs::read_link("/etc/pve/local")
            .ok()
            .and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned()));
        let host_name = || {
            let name = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
            name.trim().split('.').next().unwrap_or("").to_owned()
        };
        Self {
            root: "/".into(),
            node: node.unwrap_or_else(host_name),
            run,
            asked: HashMap::new(),
        }
    }

    fn json(&self, tool: &str, arguments: &[&str]) -> Result<Value, String> {
        let text = (self.run)(&self.root.join(tool), arguments)?;
        serde_json::from_str(&text).map_err(|e| format!("{tool} answered with something else: {e}"))
    }

    fn rows(&self, kind: &str, more: &[&str]) -> Result<Vec<Value>, String> {
        let path = format!("/nodes/localhost/{kind}");
        let arguments = [&["get", &path, "--output-format", "json"], more].concat();
        match self.json("usr/bin/pvesh", &arguments)? {
            Value::Array(rows) => Ok(rows),
            _ => Err("pvesh answered with no list".into()),
        }
    }

    fn settings(&self, directory: &str, id: &str) -> Settings {
        let file = self.root.join("etc/pve").join(directory);
        fs::read_to_string(file.join(format!("{id}.conf")))
            .map(|text| Settings::read(&text))
            .unwrap_or_default()
    }
}

#[cfg(target_os = "linux")]
fn run(tool: &Path, arguments: &[&str]) -> Result<String, String> {
    let failed = |why: &str| format!("{} failed: {why}", tool.display());
    let out = Command::new("/usr/bin/timeout")
        .args(["-k", "5", "60"])
        .arg(tool)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| failed(&e.to_string()))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(failed(said.lines().next().unwrap_or("it took too long")));
    }
    String::from_utf8(out.stdout).map_err(|e| failed(&e.to_string()))
}

/// What is needed of a guest's settings, and nothing else of them.
#[derive(Debug, Default, PartialEq)]
struct Settings {
    system_uuid: String,
    mac_addresses: Vec<String>,
    storage_bytes: u64,
    os: String,
    has_agent: bool,
}

impl Settings {
    fn read(text: &str) -> Self {
        let mut found = Self::default();
        // Snapshots follow, each in a section of its own.
        for line in text.lines().take_while(|l| !l.starts_with('[')) {
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            let number = key.trim_start_matches(|c: char| c.is_ascii_lowercase());
            let numbered = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
            let name = &key[..key.len() - number.len()];
            let mut parts = value
                .trim()
                .split(',')
                .map(|p| p.split_once('=').unwrap_or(("", p)));
            match name {
                "smbios" if numbered => {
                    if let Some((_, uuid)) = parts.find(|(k, _)| *k == "uuid") {
                        found.system_uuid = uuid.to_ascii_lowercase();
                    }
                }
                "net" if numbered => {
                    let address = parts.find(|(_, v)| is_mac_address(v));
                    found
                        .mac_addresses
                        .extend(address.map(|(_, a)| a.to_ascii_lowercase()));
                }
                "ide" | "sata" | "scsi" | "virtio" | "mp" if numbered => {
                    found.storage_bytes += disk_size(parts);
                }
                "rootfs" => found.storage_bytes += disk_size(parts),
                "ostype" => found.os = os_name(value.trim()),
                "agent" => {
                    found.has_agent = parts.any(|(k, v)| {
                        matches!(k, "" | "enabled") && matches!(v, "1" | "yes" | "on" | "true")
                    });
                }
                _ => {}
            }
        }
        found
    }
}

fn is_mac_address(text: &str) -> bool {
    text.len() == 17
        && text.split(':').count() == 6
        && text
            .split(':')
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 0 for a drive, and for a folder of the host's.
fn disk_size<'a>(parts: impl Iterator<Item = (&'a str, &'a str)>) -> u64 {
    let mut size = 0;
    for (key, value) in parts {
        match (key, value) {
            ("media", "cdrom") => return 0,
            ("size", text) => size = bytes(text),
            _ => {}
        }
    }
    size
}

/// "32G", "528K" or "4194304".
fn bytes(text: &str) -> u64 {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match text[digits.len()..].chars().next() {
        None => 1.0,
        Some('K') => 1024.0,
        Some('M') => 1024.0 * 1024.0,
        Some('G') => 1024.0 * 1024.0 * 1024.0,
        Some('T') => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        Some(_) => return 0,
    };
    whole(digits.parse::<f64>().unwrap_or(0.0) * unit)
}

/// What Proxmox's own pages call the setting; a container's names its
/// distribution.
fn os_name(setting: &str) -> String {
    match setting {
        "l24" | "l26" => "Linux",
        "win11" => "Windows 11/2022/2025",
        "win10" => "Windows 10/2016/2019",
        "win8" => "Windows 8/2012",
        "win7" => "Windows 7/2008 R2",
        "w2k8" => "Windows Vista/2008",
        "wvista" => "Windows Vista",
        "wxp" => "Windows XP/2003",
        "w2k3" => "Windows 2003",
        "w2k" => "Windows 2000",
        "solaris" => "Solaris",
        "other" | "unmanaged" => "",
        "archlinux" => "Arch Linux",
        "centos" => "CentOS",
        "nixos" => "NixOS",
        "opensuse" => "openSUSE",
        other => {
            let mut letters = other.chars();
            let first = letters.next().map(|c| c.to_ascii_uppercase());
            return tidy(&first.into_iter().chain(letters).collect::<String>());
        }
    }
    .to_owned()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(number: f64) -> u64 {
    number.ceil().max(0.0) as u64
}

/// Some versions write a number as text.
fn number(row: &Value, key: &str) -> u64 {
    match &row[key] {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(whole))
            .unwrap_or_default(),
        Value::String(s) => s.parse().map(whole).unwrap_or_default(),
        _ => 0,
    }
}

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}

fn state(row: &Value) -> (guest::State, String) {
    // QEMU's own word is there only for virtual machines, and says more.
    let word = Some(text(row, "qmpstatus"))
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| text(row, "status"));
    let state = match word {
        "running" => guest::State::Running,
        "stopped" if text(row, "lock") == "suspended" => guest::State::Saved,
        "stopped" => guest::State::Stopped,
        "paused" => guest::State::Paused,
        other => return (guest::State::Other, tidy(other)),
    };
    (state, String::new())
}

fn guest(row: &Value, kind: guest::Kind, settings: Settings) -> Guest {
    let (state, state_word) = state(row);
    let runs = state == guest::State::Running;
    Guest {
        kind: kind.into(),
        id: number(row, "vmid").to_string(),
        name: tidy(text(row, "name")),
        state: state.into(),
        state_word,
        processors: number(row, "cpus").try_into().unwrap_or(0),
        memory_bytes: number(row, "maxmem"),
        memory_used_bytes: runs.then(|| number(row, "mem")),
        storage_bytes: settings.storage_bytes,
        uptime_seconds: runs.then(|| number(row, "uptime")),
        os: settings.os,
        system_uuid: settings.system_uuid,
        mac_addresses: settings.mac_addresses,
    }
}

/// The names in a directory that `read` makes something of.
fn names(directory: &Path, read: impl Fn(&str) -> Option<&str>) -> Vec<String> {
    let Ok(all) = fs::read_dir(directory) else {
        return Vec::new();
    };
    all.flatten()
        .filter_map(|e| read(&e.file_name().to_string_lossy()).map(str::to_owned))
        .collect()
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

impl Source for Proxmox {
    /// Four files and directories that are in memory: which guests this node
    /// has and in which version of their settings, what Proxmox's own
    /// statistics said of their state within the last ten seconds, and, for
    /// when nobody keeps those, which run.
    fn glance(&mut self) -> Result<String, String> {
        let pve = self.root.join("etc/pve");
        let list = fs::read_to_string(pve.join(".vmlist"))
            .map_err(|e| format!("cannot read Proxmox's list: {e}"))?;
        let list: Value =
            serde_json::from_str(&list).map_err(|e| format!("cannot read Proxmox's list: {e}"))?;
        let mut seen = Vec::new();
        let mine: HashMap<&str, &Value> = list["ids"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, about)| text(about, "node") == self.node)
            .map(|(id, about)| (id.as_str(), about))
            .collect();
        for (id, about) in &mine {
            seen.push(format!("{id} {} {}", text(about, "type"), about["version"]));
        }
        // "pve-vm-9.0/101:147:web-1:running:0:…"
        for line in fs::read_to_string(pve.join(".rrd"))
            .unwrap_or_default()
            .lines()
        {
            let mut fields = line.split(':');
            let Some((of, id)) = fields.next().and_then(|key| key.split_once('/')) else {
                continue;
            };
            if of.contains("-vm") && mine.contains_key(id) {
                seen.push(format!("{of} {id} {}", fields.nth(2).unwrap_or("")));
            }
        }
        let started = names(&self.root.join("run/qemu-server"), |n| {
            n.strip_suffix(".pid").filter(|n| is_id(n))
        });
        let containers = names(&self.root.join("sys/fs/cgroup/lxc"), |n| {
            Some(n).filter(|n| is_id(n))
        });
        seen.extend(
            started
                .iter()
                .chain(&containers)
                .map(|id| format!("{id} runs")),
        );
        seen.sort_unstable();
        Ok(seen.join("\n"))
    }

    fn list(&mut self) -> Result<Vec<Guest>, String> {
        let machines = self.rows("qemu", &["--full", "1"])?;
        let containers = self.rows("lxc", &[])?;
        let mut guests = Vec::new();
        let mut before = std::mem::take(&mut self.asked);
        for row in &machines {
            // What others are made from, which never runs.
            if number(row, "template") == 1 {
                continue;
            }
            let id = number(row, "vmid").to_string();
            let settings = self.settings("qemu-server", &id);
            let has_agent = settings.has_agent;
            let mut found = guest(row, guest::Kind::VirtualMachine, settings);
            let pid = number(row, "pid");
            if has_agent {
                let mut asked = before.remove(&id).unwrap_or(Asked {
                    pid,
                    os: None,
                    answered: false,
                    tries: 0,
                    wait: 0,
                });
                if pid != 0 && asked.pid != pid {
                    asked = Asked {
                        pid,
                        os: asked.os,
                        answered: false,
                        tries: 0,
                        wait: 0,
                    };
                }
                if let Some(os) = &asked.os {
                    found.os.clone_from(os);
                }
                self.asked.insert(id, asked);
            }
            guests.push(found);
        }
        for row in &containers {
            if number(row, "template") == 1 {
                continue;
            }
            let settings = self.settings("lxc", &number(row, "vmid").to_string());
            guests.push(guest(row, guest::Kind::Container, settings));
        }
        guests.sort_by_key(|g| (g.id.parse::<u64>().unwrap_or(0), g.kind));
        Ok(guests)
    }

    fn ask_some(&mut self, list: &mut [Guest]) -> bool {
        let mut left = ASKED_AT_ONCE;
        let mut learned = false;
        for guest in list {
            if guest.state() != guest::State::Running || guest.kind() != guest::Kind::VirtualMachine
            {
                continue;
            }
            match self.asked.get_mut(&guest.id) {
                Some(a) if !a.answered && a.wait == 0 && left > 0 => {}
                Some(a) => {
                    a.wait = a.wait.saturating_sub(1);
                    continue;
                }
                None => continue,
            }
            left -= 1;
            let answer = self.json("usr/sbin/qm", &["guest", "cmd", &guest.id, "get-osinfo"]);
            let Some(asked) = self.asked.get_mut(&guest.id) else {
                continue;
            };
            let os = answer.ok().map(|a| {
                let name = Some(text(&a, "pretty-name")).filter(|n| !n.is_empty());
                tidy(name.unwrap_or_else(|| text(&a, "name")))
            });
            if let Some(os) = os {
                asked.answered = true;
                if !os.is_empty() && guest.os != os {
                    guest.os.clone_from(&os);
                    learned = true;
                }
                asked.os = Some(os).filter(|os| !os.is_empty());
            } else {
                asked.wait = 1u32
                    .checked_shl(asked.tries)
                    .unwrap_or(LONGEST_WAIT)
                    .min(LONGEST_WAIT);
                asked.tries += 1;
            }
        }
        learned
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// What Proxmox VE 8.4 and 9.3 answered and had in their files, with a
    /// guest in every state; see `docs/M5.md`.
    fn recorded(version: &str) -> Proxmox {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recorded");
        Proxmox {
            root: root.join(version),
            node: version.into(),
            run: |tool, arguments| {
                let root = tool.ancestors().nth(3).unwrap();
                let answer = match arguments {
                    ["get", "/nodes/localhost/qemu", .., "--full", "1"] => "qemu.json",
                    ["get", "/nodes/localhost/lxc", ..] => "lxc.json",
                    ["guest", "cmd", "110", "get-osinfo"] => "osinfo-110.json",
                    _ => return Err("QEMU guest agent is not running".into()),
                };
                fs::read_to_string(root.join("answers").join(answer)).map_err(|e| e.to_string())
            },
            asked: HashMap::new(),
        }
    }

    #[test]
    fn what_proxmox_answered_is_read() {
        for version in ["pve8", "pve9"] {
            let mut proxmox = recorded(version);
            let mut list = proxmox.list().unwrap();
            // Not 104, which is a template.
            let ids: Vec<_> = list.iter().map(|g| g.id.as_str()).collect();
            assert_eq!(ids, ["100", "101", "102", "103", "110", "200", "201"]);
            let states: Vec<_> = list.iter().map(Guest::state).collect();
            use guest::State::{Paused, Running, Saved, Stopped};
            assert_eq!(
                states,
                [Running, Paused, Saved, Stopped, Running, Running, Stopped]
            );
            let web = &list[0];
            assert_eq!(web.name, "web-1");
            assert_eq!(web.kind(), guest::Kind::VirtualMachine);
            assert_eq!((web.processors, web.memory_bytes), (2, 512 << 20));
            // Both disks.
            assert_eq!(web.storage_bytes, 6 << 30);
            assert_eq!(web.mac_addresses.len(), 2);
            assert!(web.mac_addresses[0].starts_with("bc:24:11:"));
            assert_eq!(web.system_uuid.len(), 36);
            assert!(web.uptime_seconds.unwrap() > 60 && web.memory_used_bytes.unwrap() > 0);
            assert_eq!(web.os, "Linux");
            assert_eq!(list[1].os, "Windows 11/2022/2025");
            assert_eq!(
                (list[1].uptime_seconds, list[1].memory_used_bytes),
                (None, None)
            );
            // Neither its EFI variables nor its empty drive.
            assert_eq!((list[3].processors, list[3].storage_bytes), (4, 8 << 30));
            let container = &list[5];
            assert_eq!(container.kind(), guest::Kind::Container);
            assert_eq!(
                (container.name.as_str(), container.os.as_str()),
                ("proxy-1", "Alpine")
            );
            assert_eq!(container.storage_bytes, 2 << 30);
            assert_eq!(container.mac_addresses.len(), 1);
            assert_eq!(container.system_uuid, "");

            assert_eq!(list[4].os, "Linux");
            assert!(proxmox.ask_some(&mut list));
            assert_eq!(list[4].os, "Debian GNU/Linux 12 (bookworm)");
            assert!(!proxmox.ask_some(&mut list));
            assert_eq!(proxmox.list().unwrap(), list);
            // Nothing of what is written about them, or where their disks are.
            let all = format!("{list:?}");
            for secret in ["hunter2", "local:", ".raw", "vmbr0", "/data"] {
                assert!(!all.contains(secret), "{secret}");
            }
        }
    }

    #[test]
    fn a_glance_sees_every_change() {
        for version in ["pve8", "pve9"] {
            let from = recorded(version).root;
            let root = tempfile::tempdir().unwrap();
            let pve = root.path().join("etc/pve");
            fs::create_dir_all(&pve).unwrap();
            fs::create_dir_all(root.path().join("run/qemu-server")).unwrap();
            let read = |name: &str| fs::read_to_string(from.join("etc/pve").join(name)).unwrap();
            let (list, statistics) = (read(".vmlist"), read(".rrd"));
            fs::write(pve.join(".vmlist"), &list).unwrap();
            fs::write(pve.join(".rrd"), &statistics).unwrap();
            let mut proxmox = Proxmox {
                root: root.path().into(),
                ..recorded(version)
            };
            let before = proxmox.glance().unwrap();
            assert!(before.contains("101 paused"), "{before}");
            assert_eq!(proxmox.glance().unwrap(), before);
            // Only numbers.
            let later = statistics.replace(":0:", ":7:");
            assert_ne!(later, statistics);
            fs::write(pve.join(".rrd"), later).unwrap();
            assert_eq!(proxmox.glance().unwrap(), before);

            fs::write(
                pve.join(".rrd"),
                statistics.replace(":paused:", ":running:"),
            )
            .unwrap();
            let running = proxmox.glance().unwrap();
            assert_ne!(running, before);
            fs::write(root.path().join("run/qemu-server/102.pid"), "1").unwrap();
            let started = proxmox.glance().unwrap();
            assert_ne!(started, running);
            // One moves to another node.
            let node = format!("\"103\": {{ \"node\": \"{version}\"");
            assert!(list.contains(&node), "{list}");
            let moved = list.replace(&node, "\"103\": { \"node\": \"other\"");
            fs::write(pve.join(".vmlist"), moved).unwrap();
            assert_ne!(proxmox.glance().unwrap(), started);
            fs::remove_file(pve.join(".vmlist")).unwrap();
            assert!(proxmox.glance().is_err());
        }
    }

    #[test]
    fn a_guest_agent_without_an_answer_is_asked_less_and_less() {
        let mut proxmox = recorded("pve9");
        let mut list = proxmox.list().unwrap();
        proxmox.run = |_, _| Err("QEMU guest agent is not running".into());
        let mut asked = Vec::new();
        for look in 0..300 {
            let before = proxmox.asked["110"].tries;
            assert!(!proxmox.ask_some(&mut list));
            if proxmox.asked["110"].tries != before {
                asked.push(look);
            }
        }
        assert_eq!(asked[..5], [0, 2, 5, 10, 19]);
        assert_eq!(asked.len(), 9);
        assert!(proxmox.asked["110"].wait <= LONGEST_WAIT);
        // Anew once it was started again.
        proxmox.asked.get_mut("110").unwrap().pid = 1;
        proxmox.run = recorded("pve9").run;
        list = proxmox.list().unwrap();
        assert!(proxmox.ask_some(&mut list));
    }

    #[test]
    fn settings_are_read_up_to_the_first_snapshot() {
        let settings = Settings::read(
            "agent: enabled=1,fstrim_cloned_disks=1\nide2: local:iso/a.iso,media=cdrom,size=3G\n\
             virtio0: ceph:vm-1-disk-0,iothread=1,size=1.5T\nscsi1: /dev/sdb\nunused0: a:b,size=9G\n\
             net0: virtio,bridge=vmbr0,macaddr=BC:24:11:00:00:01\n\
             smbios1: base64=1,manufacturer=QQ==,uuid=ABCDEF00-0000-0000-0000-000000000001\n\n\
             [before]\nscsi0: local:1,size=8G\nsmbios1: uuid=other\n",
        );
        assert_eq!(
            settings,
            Settings {
                system_uuid: "abcdef00-0000-0000-0000-000000000001".into(),
                mac_addresses: vec!["bc:24:11:00:00:01".into()],
                storage_bytes: 3 << 39,
                os: String::new(),
                has_agent: true,
            }
        );
        assert!(!Settings::read("agent: 0,type=virtio").has_agent);
        assert!(!Settings::read("agent: enabled=0").has_agent);
        assert_eq!(Settings::read(""), Settings::default());
        // A bind mount has no size.
        assert_eq!(Settings::read("mp0: /srv,mp=/srv").storage_bytes, 0);
    }

    #[test]
    fn other_states_are_said_in_its_word() {
        let row = serde_json::json!({ "status": "running", "qmpstatus": "io-error" });
        assert_eq!(state(&row), (guest::State::Other, "io-error".into()));
        assert_eq!(number(&serde_json::json!({ "cpus": 0.5 }), "cpus"), 1);
        assert_eq!(number(&serde_json::json!({ "vmid": "200" }), "vmid"), 200);
    }
}
