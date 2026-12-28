// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How the device is doing: processor, memory, volumes and network.

use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sysinfo::{Disk, DiskRefreshKind, Disks, System};
use wire::{Sample, VolumeUse};

use crate::platform;

/// How often to look for volumes that came or went.
const LIST_EVERY: Duration = Duration::from_secs(60);

/// Takes samples. Rates are over the time since the one before, so whoever
/// samples at a pace of their own needs a meter of their own.
pub struct Meter {
    system: System,
    disks: Disks,
    listed: Option<Instant>,
    before: Option<Traffic>,
}

struct Traffic {
    at: Instant,
    adapters: HashMap<String, (u64, u64)>,
}

impl Meter {
    /// `None` on a system that cannot be measured.
    pub fn new() -> Option<Self> {
        Some(Self {
            system: System::new().ok()?,
            disks: Disks::new().ok()?,
            listed: None,
            before: None,
        })
    }

    /// Measures now, with the volumes or without. `None` the first time:
    /// there is nothing yet to compare with.
    pub fn sample(&mut self, volumes: bool) -> Option<Sample> {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        let traffic = self.traffic();
        let volumes = if volumes { self.volumes() } else { Vec::new() };
        let (received, sent) = traffic?;
        Some(Sample {
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok())
                .unwrap_or(0),
            cpu_percent: f64::from(self.system.global_cpu_usage()).clamp(0.0, 100.0),
            memory_used: self.system.used_memory(),
            memory_total: self.system.total_memory(),
            swap_used: self.system.used_swap(),
            swap_total: self.system.total_swap(),
            sent,
            received,
            volumes,
        })
    }

    /// Bytes received and sent per second since the last time.
    fn traffic(&mut self) -> Option<(f64, f64)> {
        let now = Traffic {
            at: Instant::now(),
            adapters: platform::traffic()
                .into_iter()
                .map(|(name, received, sent)| (name, (received, sent)))
                .collect(),
        };
        let before = self.before.replace(now)?;
        let now = self.before.as_ref()?;
        let seconds = now.at.duration_since(before.at).as_secs_f64();
        if seconds <= 0.0 {
            return None;
        }
        let (mut received, mut sent) = (0, 0);
        for (name, (r, s)) in &now.adapters {
            // One that is new, or started counting again, has no past.
            if let Some((r0, s0)) = before.adapters.get(name) {
                received += r.saturating_sub(*r0);
                sent += s.saturating_sub(*s0);
            }
        }
        #[allow(clippy::cast_precision_loss)]
        Some((received as f64 / seconds, sent as f64 / seconds))
    }

    fn volumes(&mut self) -> Vec<VolumeUse> {
        let kind = DiskRefreshKind::nothing().with_storage();
        // macOS remembers what is free with the object that was asked, for as
        // long as that is used: only a new list has new ones.
        let stale = cfg!(target_os = "macos");
        if stale || self.listed.is_none_or(|at| at.elapsed() >= LIST_EVERY) {
            self.disks.refresh_specifics(true, kind);
            self.listed = Some(Instant::now());
        } else {
            for disk in &mut self.disks {
                disk.refresh_specifics(kind);
            }
        }
        local(&self.disks)
            .into_iter()
            .map(|disk| VolumeUse {
                name: name(disk.mount_point()),
                used: disk.total_space().saturating_sub(disk.available_space()),
                total: disk.total_space(),
            })
            .collect()
    }
}

/// The local, fixed volumes, each once however often it is mounted.
pub(crate) fn local(disks: &Disks) -> Vec<&Disk> {
    let mut local: Vec<&Disk> = disks
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() > 0 && platform::is_local(d))
        .collect();
    local.sort_by_key(|d| (d.mount_point().as_os_str().len(), d.mount_point()));
    let mut devices = Vec::new();
    if cfg!(target_os = "linux") {
        local.retain(|d| {
            let new = !devices.contains(&d.name());
            devices.push(d.name());
            new
        });
    }
    local.sort_by_key(|d| d.mount_point());
    local
}

/// "C:" on Windows, the mount point elsewhere.
pub(crate) fn name(mount_point: &Path) -> String {
    let name = mount_point.to_string_lossy();
    if cfg!(windows) {
        name.trim_end_matches('\\').to_owned()
    } else {
        name.into_owned()
    }
}

/// Whether two names are of the same volume, as people write them.
pub fn same_volume(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        let plain = |n: &str| n.trim().trim_end_matches(['\\', '/']).to_lowercase();
        plain(a).trim_end_matches(':') == plain(b).trim_end_matches(':')
    } else {
        let plain = |n: &str| n.trim().trim_end_matches('/').to_owned();
        plain(a) == plain(b)
    }
}

/// Whether the system starts from this volume.
pub fn is_system_volume(name: &str) -> bool {
    if cfg!(windows) {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned());
        same_volume(name, &drive)
    } else {
        name == "/"
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn this_machine_is_measured() {
        let mut meter = Meter::new().unwrap();
        assert!(meter.sample(true).is_none());
        std::thread::sleep(Duration::from_millis(300));
        let sample = meter.sample(true).unwrap();
        println!("{sample:#?}");
        assert!((0.0..=100.0).contains(&sample.cpu_percent));
        assert!(sample.memory_used > 0 && sample.memory_used < sample.memory_total);
        assert!(sample.swap_used <= sample.swap_total);
        assert!(sample.sent >= 0.0 && sample.received >= 0.0);
        let system = sample
            .volumes
            .iter()
            .find(|v| is_system_volume(&v.name))
            .unwrap();
        assert!(system.used > 0 && system.used < system.total);
        let mut names: Vec<_> = sample.volumes.iter().map(|v| &v.name).collect();
        names.dedup();
        assert_eq!(names.len(), sample.volumes.len());

        assert!(meter.sample(false).unwrap().volumes.is_empty());
    }

    #[test]
    fn volumes_are_known_as_people_write_them() {
        if cfg!(windows) {
            assert!(same_volume("C:", "c:\\"));
            assert!(same_volume("D:", "D"));
            assert!(!same_volume("C:", "D:"));
        } else {
            assert!(same_volume("/var", "/var/"));
            assert!(same_volume("/", "/"));
            assert!(!same_volume("/var", "/VAR"));
        }
    }
}
