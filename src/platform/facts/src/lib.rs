// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the operating system knows about the device: the facts an agent
//! reports, how it is doing, what it is made of, and the identifier a device is recognized by.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

mod inventory;
mod measure;

pub use inventory::inventory;
pub use measure::{Meter, is_system_volume, same_volume};
use wire::{DeviceType, Facts};

/// Everything that can be found out now. What cannot is empty.
pub fn look() -> Facts {
    let (os_name, os_version) = platform::os();
    Facts {
        host_name: platform::host_name().unwrap_or_default(),
        os_family: platform::FAMILY.into(),
        os_name,
        os_version,
        arch: std::env::consts::ARCH.to_owned(),
        device_type: match hypervisor() {
            Some(_) => DeviceType::Hypervisor,
            None => platform::device_type(),
        }
        .into(),
        is_virtual: platform::is_virtual(),
        last_user: platform::last_user().unwrap_or_default(),
        last_restart: platform::last_restart().unwrap_or_default(),
    }
}

/// What runs virtual machines on this device, when that is its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hypervisor {
    Proxmox,
    HyperV,
}

/// Looks every time: a server becomes one while it runs.
pub fn hypervisor() -> Option<Hypervisor> {
    platform::hypervisor()
}

/// When the system started, in seconds since 1970.
pub fn last_restart() -> Option<i64> {
    platform::last_restart()
}

/// Whether anybody is signed in, at the console or from elsewhere. Only
/// Windows is asked, yet.
pub fn signed_in() -> bool {
    #[cfg(windows)]
    return service::os::signed_in();
    #[cfg(not(windows))]
    false
}

/// The SHA-256 of the identifier the operating system gave this machine, in
/// hexadecimal; `None` if it has none. The identifier itself stays here.
pub fn machine_id() -> Option<String> {
    let id = platform::machine_id()?;
    let id = id.trim().to_ascii_lowercase();
    (!id.is_empty()).then(|| signing::sha256_hex(format!("outpost machine {id}").as_bytes()))
}

/// Runs a tool of the system, for the first line it prints.
#[cfg(target_os = "macos")]
fn ask(program: &str, arguments: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.lines().next()?.trim();
    (out.status.success() && !line.is_empty()).then(|| line.to_owned())
}

/// What a processor says about running under a hypervisor.
#[cfg(all(target_arch = "x86_64", not(target_os = "macos")))]
fn under_hypervisor() -> bool {
    use std::arch::x86_64::__cpuid;

    // Bit 31 of ECX: reserved for hypervisors to say that they are there.
    if __cpuid(1).ecx & (1 << 31) == 0 {
        return false;
    }
    // Windows itself runs on Hyper-V when that or a feature built on it is
    // on. It is the partition that may create others, on the real machine.
    let vendor = __cpuid(0x4000_0000);
    let hyper_v = [vendor.ebx, vendor.ecx, vendor.edx].map(u32::to_le_bytes)
        == [*b"Micr", *b"osof", *b"t Hv"];
    let may_create_partitions = || __cpuid(0x4000_0003).ebx & 1 == 1;
    !(hyper_v && may_create_partitions())
}

#[cfg(all(not(target_arch = "x86_64"), not(target_os = "macos")))]
fn under_hypervisor() -> bool {
    false
}

/// Whether the firmware's maker and model are a hypervisor's.
#[cfg(not(target_os = "macos"))]
fn is_virtual_model(maker: &str, model: &str) -> bool {
    let (maker, model) = (maker.to_lowercase(), model.to_lowercase());
    [
        "qemu", "vmware", "innotek", "xen", "parallels", "bochs", "bhyve", "nutanix", "red hat",
        "openstack", "amazon ec2", "google compute", "digitalocean",
    ]
    .iter()
    .any(|name| maker.contains(name))
        // Real machines come from Microsoft, Amazon and Google, too.
        || ["virtual machine", "virtualbox", "vmware", "kvm", "google compute engine", "hvm domu"]
            .iter()
            .any(|name| model.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_is_known() {
        let facts = look();
        println!("{facts:#?}");
        assert!(!facts.host_name.is_empty());
        assert!(!facts.os_name.is_empty());
        assert_ne!(facts.device_type, 0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let restart = u64::try_from(facts.last_restart).unwrap_or(0);
        assert!(restart > 1_500_000_000 && restart <= now, "{restart}");
        assert!(!facts.last_user.contains(['\\', '\0']));
    }

    #[test]
    fn the_machine_id_is_hashed_and_stable() {
        // A container may have none.
        let Some(id) = machine_id() else { return };
        assert_eq!(id.len(), 64);
        assert_eq!(machine_id(), Some(id));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn hypervisors_are_known_by_their_firmware() {
        for (maker, model) in [
            ("QEMU", "Standard PC (Q35 + ICH9, 2009)"),
            ("Microsoft Corporation", "Virtual Machine"),
            ("VMware, Inc.", "VMware20,1"),
            ("innotek GmbH", "VirtualBox"),
            ("Google", "Google Compute Engine"),
        ] {
            assert!(is_virtual_model(maker, model), "{maker} {model}");
        }
        for (maker, model) in [
            ("Microsoft Corporation", "Surface Laptop 5"),
            ("Dell Inc.", "PowerEdge R650"),
            ("LENOVO", "20XW0055US"),
            ("Google", "Eve"),
        ] {
            assert!(!is_virtual_model(maker, model), "{maker} {model}");
        }
    }
}
