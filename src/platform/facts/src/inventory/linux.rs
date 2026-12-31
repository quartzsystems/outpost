// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Linux: from the kernel's files and the package database.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
};

use wire::{
    Disk, GraphicsCard, Peripheral, Share, Software, Tpm, UserAccount, disk, peripheral::Kind,
    share, user_account,
};

use super::{Link, Machine, Sections, date, date_of, monitor_name};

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
        // A container is shown its host's.
        system_uuid: if Path::new("/run/systemd/container").exists() {
            String::new()
        } else {
            dmi("product_uuid")
        },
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

/// The kernel knows the gateways. How an address came about is known only to
/// whichever program saw to it.
pub fn links() -> HashMap<String, Link> {
    let mut links: HashMap<String, Link> = HashMap::new();
    for (name, gateway) in gateways(&line("/proc/net/route")) {
        links
            .entry(name)
            .or_default()
            .gateways
            .push(gateway.to_string());
    }
    links
}

/// From the kernel's table of routes: adapters and where they send what is
/// for elsewhere.
fn gateways(routes: &str) -> Vec<(String, Ipv4Addr)> {
    routes
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut fields = l.split_whitespace();
            let (name, to, by) = (fields.next()?, fields.next()?, fields.next()?);
            // As the memory has it, which is the network's order.
            let by = Ipv4Addr::from(u32::from_str_radix(by, 16).ok()?.to_ne_bytes());
            (to == "00000000" && !by.is_unspecified()).then(|| (name.to_owned(), by))
        })
        .collect()
}

pub fn sections() -> Sections {
    let read = |path: &str| fs::read_to_string(path).ok();
    Sections {
        tpm: Some(tpm(Path::new("/sys/class/tpm/tpm0"))),
        graphics_cards: Some(graphics_cards()),
        peripherals: Some(peripherals()),
        user_accounts: read("/etc/passwd")
            .map(|users| accounts(&users, &read("/etc/group").unwrap_or_default())),
        shares: Some(
            [
                samba(&read("/etc/samba/smb.conf").unwrap_or_default()),
                nfs(&read("/etc/exports").unwrap_or_default()),
            ]
            .concat(),
        ),
    }
}

fn entries(directory: impl AsRef<Path>) -> Vec<(String, PathBuf)> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect()
}

/// The kernel tells more of the older ones.
fn tpm(at: &Path) -> Tpm {
    if !at.exists() {
        return Tpm::default();
    }
    let caps = line(at.join("device/caps"));
    let cap = |name: &str| {
        caps.lines()
            .find_map(|l| l.strip_prefix(name))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let is = |name: &str| match line(at.join("device").join(name)).as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    };
    let maker = u32::from_str_radix(cap("Manufacturer:").trim_start_matches("0x"), 16);
    Tpm {
        present: true,
        enabled: is("enabled"),
        activated: is("active"),
        owned: is("owned"),
        manufacturer: maker
            .map(|m| String::from_utf8_lossy(&m.to_be_bytes()).into_owned())
            .unwrap_or_default(),
        manufacturer_version: cap("Firmware version:"),
        specification: match line(at.join("tpm_version_major")).as_str() {
            "2" => "2.0".to_owned(),
            "1" => "1.2".to_owned(),
            _ => cap("TCG version:"),
        },
    }
}

fn graphics_cards() -> Vec<GraphicsCard> {
    let id = |path: PathBuf| line(path).trim_start_matches("0x").to_owned();
    let cards: Vec<(String, String)> = entries("/sys/bus/pci/devices")
        .into_iter()
        .filter(|(_, at)| line(at.join("class")).starts_with("0x03"))
        .map(|(_, at)| (id(at.join("vendor")), id(at.join("device"))))
        .collect();
    if cards.is_empty() {
        return Vec::new();
    }
    let names = ["/usr/share/misc/pci.ids", "/usr/share/hwdata/pci.ids"]
        .iter()
        .find_map(|p| fs::read(p).ok())
        .map(|t| String::from_utf8_lossy(&t).into_owned())
        .unwrap_or_default();
    cards
        .iter()
        .map(|(vendor, device)| GraphicsCard {
            name: pci_name(&names, vendor, device)
                .unwrap_or_else(|| format!("PCI {vendor}:{device}")),
            ..GraphicsCard::default()
        })
        .collect()
}

/// From the list that many systems have: makers, and under each its devices
/// behind a tab.
fn pci_name(names: &str, vendor: &str, device: &str) -> Option<String> {
    let mut lines = names.lines();
    let maker = lines.find_map(|l| l.strip_prefix(vendor)?.strip_prefix("  "))?;
    let device = lines
        .take_while(|l| l.starts_with(['\t', '#']))
        .find_map(|l| {
            l.strip_prefix('\t')?
                .strip_prefix(device)?
                .strip_prefix("  ")
        });
    Some(device.map_or_else(|| maker.to_owned(), |d| format!("{maker} {d}")))
}

/// What is on the USB, and the monitors.
fn peripherals() -> Vec<Peripheral> {
    let mut found = Vec::new();
    let usb = entries("/sys/bus/usb/devices");
    for (name, at) in &usb {
        // Not its functions, the ports themselves, hubs or what is built in.
        if name.contains(':')
            || name.starts_with("usb")
            || line(at.join("bDeviceClass")) == "09"
            || line(at.join("removable")) == "fixed"
        {
            continue;
        }
        let functions: BTreeSet<_> = usb
            .iter()
            .filter(|(n, _)| n.split_once(':').is_some_and(|(of, _)| of == name))
            .filter_map(|(_, at)| {
                usb_kind(
                    &line(at.join("bInterfaceClass")),
                    &line(at.join("bInterfaceProtocol")),
                )
            })
            .collect();
        let (product, maker) = (line(at.join("product")), line(at.join("manufacturer")));
        let functions = if functions.is_empty() {
            BTreeSet::from([Kind::Usb])
        } else {
            functions
        };
        found.extend(functions.into_iter().map(|kind| Peripheral {
            kind: kind.into(),
            name: if product.is_empty() {
                format!(
                    "USB {}:{}",
                    line(at.join("idVendor")),
                    line(at.join("idProduct"))
                )
            } else {
                product.clone()
            },
            description: maker.clone(),
        }));
    }
    for (connector, at) in entries("/sys/class/drm") {
        // Those built in are on one of these.
        let inside = ["eDP", "LVDS", "DSI"].iter().any(|i| connector.contains(i));
        let edid = fs::read(at.join("edid")).unwrap_or_default();
        if !inside && !edid.is_empty() {
            found.push(Peripheral {
                kind: Kind::Monitor.into(),
                name: monitor_name(&edid).unwrap_or_else(|| "Monitor".to_owned()),
                description: connector
                    .split_once('-')
                    .map(|(_, port)| port.to_owned())
                    .unwrap_or_default(),
            });
        }
    }
    found
}

fn usb_kind(class: &str, protocol: &str) -> Option<Kind> {
    Some(match (class, protocol) {
        ("03", "01") => Kind::Keyboard,
        ("03", "02") => Kind::Mouse,
        ("07", _) => Kind::Printer,
        ("0e", _) => Kind::Camera,
        ("01", _) => Kind::Audio,
        _ => return None,
    })
}

/// People's accounts and root. Whether a password is locked is in a file with
/// the passwords, which is left alone.
fn accounts(passwd: &str, group: &str) -> Vec<UserAccount> {
    let admins: HashSet<&str> = group
        .lines()
        .filter_map(|l| {
            let mut fields = l.split(':');
            let name = fields.next()?;
            ["sudo", "wheel", "admin"]
                .contains(&name)
                .then(|| fields.nth(2))?
        })
        .flat_map(|members| members.split(','))
        .collect();
    passwd
        .lines()
        .filter_map(|l| {
            let fields: Vec<_> = l.split(':').collect();
            let [name, _, id, _, _, _, shell] = fields[..] else {
                return None;
            };
            let id: u32 = id.parse().ok()?;
            // The others are the system's.
            (id == 0 || (1000..=60_000).contains(&id)).then(|| UserAccount {
                name: name.to_owned(),
                kind: if id == 0 || admins.contains(name) {
                    user_account::Kind::Administrator
                } else {
                    user_account::Kind::Standard
                }
                .into(),
                enabled: Some(!["/nologin", "/false"].iter().any(|s| shell.ends_with(s))),
                locked: None,
            })
        })
        .collect()
}

/// The folders and printers in Samba's settings.
fn samba(settings: &str) -> Vec<Share> {
    let mut shares = Vec::new();
    let mut current: Option<(String, HashMap<String, String>)> = None;
    for l in settings.lines().map(str::trim).chain(["[]"]) {
        if let Some(name) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            shares.extend(current.take().and_then(|(n, s)| samba_share(&n, &s)));
            current = Some((name.trim().to_owned(), HashMap::new()));
        } else if let (Some((_, settings)), Some((key, value))) = (&mut current, l.split_once('='))
            && !l.starts_with(['#', ';'])
        {
            settings.insert(key.trim().to_lowercase(), value.trim().to_owned());
        }
    }
    shares
}

fn samba_share(name: &str, settings: &HashMap<String, String>) -> Option<Share> {
    if name.is_empty() || name.eq_ignore_ascii_case("global") {
        return None;
    }
    let get = |keys: &[&str]| keys.iter().find_map(|k| settings.get(*k));
    let yes = |keys: &[&str]| {
        get(keys).map(|v| ["yes", "true", "1"].contains(&v.to_lowercase().as_str()))
    };
    let writable = yes(&["writable", "writeable", "write ok"])
        .or_else(|| yes(&["read only"]).map(|r| !r))
        .unwrap_or(false);
    let who = if let Some(users) = get(&["valid users"]) {
        users.as_str()
    } else if yes(&["guest ok", "public"]) == Some(true) {
        "Everyone"
    } else {
        "Users"
    };
    Some(Share {
        name: name.to_owned(),
        caption: get(&["comment"]).cloned().unwrap_or_default(),
        kind: if yes(&["printable", "print ok"]) == Some(true) {
            share::Kind::Printer
        } else {
            share::Kind::Folder
        }
        .into(),
        administrative: false,
        access: format!("{who}: {}", if writable { "Change" } else { "Read" }),
        path: get(&["path", "directory"]).cloned().unwrap_or_default(),
    })
}

/// The folders shared over NFS: "/srv/data 192.0.2.0/24(rw) backup(ro)".
fn nfs(exports: &str) -> Vec<Share> {
    exports
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('/'))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let path = words.next()?;
            let clients: Vec<_> = words
                .take_while(|w| !w.starts_with('#'))
                .map(|w| {
                    let (who, options) = w.split_once('(').unwrap_or((w, ""));
                    let who = if who.is_empty() || who == "*" {
                        "Everyone"
                    } else {
                        who
                    };
                    let writable = options.trim_end_matches(')').split(',').any(|o| o == "rw");
                    format!("{who}: {}", if writable { "Change" } else { "Read" })
                })
                .collect();
            Some(Share {
                name: path.to_owned(),
                caption: "NFS".to_owned(),
                kind: share::Kind::Folder.into(),
                administrative: false,
                access: clients.join("; "),
                path: path.to_owned(),
            })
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
    fn default_routes_have_gateways() {
        let routes = format!(
            "Iface\tDestination\tGateway\tFlags\neth0\t00000000\t{:08X}\t0003\n\
             eth0\t000200C0\t00000000\t0001\nwg0\t00000000\t00000000\t0001\n",
            u32::from_ne_bytes([192, 0, 2, 1])
        );
        assert_eq!(
            gateways(&routes),
            [("eth0".to_owned(), Ipv4Addr::new(192, 0, 2, 1))]
        );
    }

    #[test]
    fn a_tpm_is_there_or_not() {
        let at = tempfile::tempdir().unwrap();
        assert!(!tpm(&at.path().join("tpm0")).present);
        fs::write(at.path().join("tpm_version_major"), "2\n").unwrap();
        let found = tpm(at.path());
        assert!(found.present && found.enabled.is_none());
        assert_eq!(found.specification, "2.0");
        fs::create_dir(at.path().join("device")).unwrap();
        fs::remove_file(at.path().join("tpm_version_major")).unwrap();
        fs::write(at.path().join("device/enabled"), "1\n").unwrap();
        fs::write(
            at.path().join("device/caps"),
            "Manufacturer: 0x49465800\nTCG version: 1.2\nFirmware version: 3.19\n",
        )
        .unwrap();
        let found = tpm(at.path());
        assert_eq!(found.enabled, Some(true));
        assert_eq!(super::super::maker(&found.manufacturer), "Infineon");
        assert_eq!(
            (&*found.specification, &*found.manufacturer_version),
            ("1.2", "3.19")
        );
    }

    #[test]
    fn graphics_cards_have_names() {
        let names = "# list\n10de  NVIDIA Corporation\n\t2204  GA102\n\t\t1043 1  Board\n\
                     \t2206  GA102 [RTX 3080]\n8086  Intel Corporation\n\t9999  Other\n";
        let name = |v, d| pci_name(names, v, d);
        assert_eq!(
            name("10de", "2206").as_deref(),
            Some("NVIDIA Corporation GA102 [RTX 3080]")
        );
        assert_eq!(name("10de", "9999").as_deref(), Some("NVIDIA Corporation"));
        assert_eq!(name("ffff", "1"), None);
    }

    #[test]
    fn accounts_are_peoples_and_root() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\ndaemon:x:1:1::/:/usr/sbin/nologin\n\
                      ada:x:1000:1000:Ada:/home/ada:/bin/bash\n\
                      old:x:1001:1001::/home/old:/usr/sbin/nologin\n\
                      nobody:x:65534:65534::/:/usr/sbin/nologin\n";
        let found = accounts(passwd, "adm:x:4:old\nsudo:x:27:ada,eve\n");
        let seen: Vec<_> = found
            .iter()
            .map(|a| (&*a.name, a.kind(), a.enabled))
            .collect();
        use user_account::Kind::{Administrator, Standard};
        assert_eq!(
            seen,
            [
                ("root", Administrator, Some(true)),
                ("ada", Administrator, Some(true)),
                ("old", Standard, Some(false)),
            ]
        );
    }

    #[test]
    fn shared_folders_are_read() {
        let found = samba(
            "[global]\n  workgroup = X\n[data]\n  comment = Our files\n  path = /srv/data\n\
             ; writable = no\n  read only = no\n  valid users = @staff\n\
             [printers]\n printable = yes\n guest ok = yes\n",
        );
        assert_eq!(found.len(), 2);
        assert_eq!(
            (&*found[0].caption, &*found[0].path, &*found[0].access),
            ("Our files", "/srv/data", "@staff: Change")
        );
        assert_eq!(found[1].kind(), share::Kind::Printer);
        assert_eq!(found[1].access, "Everyone: Read");
        let found = nfs("# none\n/srv/nfs 192.0.2.0/24(rw,sync) *(ro)\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].access, "192.0.2.0/24: Change; Everyone: Read");
    }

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
