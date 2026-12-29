// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A policy as a device's agents get it.

use model::{Check, CheckKind, FreeSpace, Policy, Severity, Volumes};
use wire::{check::Kind, disk_check};

pub fn severity(s: Severity) -> wire::Severity {
    match s {
        Severity::Warning => wire::Severity::Warning,
        Severity::Critical => wire::Severity::Critical,
    }
}

/// `None` for a check the server runs itself.
fn check(c: &Check) -> Option<wire::Check> {
    let kind = match &c.kind {
        CheckKind::Cpu { percent, minutes } => Kind::Cpu(wire::LoadCheck {
            percent: *percent,
            minutes: *minutes,
        }),
        CheckKind::Memory { percent, minutes } => Kind::Memory(wire::LoadCheck {
            percent: *percent,
            minutes: *minutes,
        }),
        CheckKind::Disk { free, volumes } => {
            let (volumes, names) = match volumes {
                Volumes::All => (disk_check::Volumes::All, Vec::new()),
                Volumes::System => (disk_check::Volumes::System, Vec::new()),
                Volumes::Named(names) => (disk_check::Volumes::Named, names.clone()),
            };
            Kind::Disk(wire::DiskCheck {
                free: Some(match free {
                    FreeSpace::Percent(p) => disk_check::Free::Percent(*p),
                    FreeSpace::Gigabytes(g) => disk_check::Free::Gigabytes(*g),
                }),
                volumes: volumes.into(),
                names,
            })
        }
        CheckKind::Service { windows, linux } => Kind::Service(wire::ServiceCheck {
            windows: windows.clone().unwrap_or_default(),
            linux: linux.clone().unwrap_or_default(),
        }),
        CheckKind::UpdatesMissing { days } => Kind::UpdatesMissing(wire::DaysCheck { days: *days }),
        CheckKind::RestartPending { days } => Kind::RestartPending(wire::DaysCheck { days: *days }),
        CheckKind::Offline { .. } => return None,
    };
    Some(wire::Check {
        id: c.id.to_string(),
        name: c.name.clone(),
        severity: severity(c.severity).into(),
        kind: Some(kind),
    })
}

/// An Endpoint policy; `None` for one of another kind.
pub fn to_wire(p: &Policy) -> Option<wire::Policy> {
    let settings = p.content.endpoint()?;
    Some(wire::Policy {
        id: p.id.to_string(),
        version: p.version.unsigned_abs(),
        checks: settings.enabled().filter_map(check).collect(),
        remote_access: settings.remote_access,
        scripts: settings.scripts,
        terminal: settings.terminal,
    })
}
