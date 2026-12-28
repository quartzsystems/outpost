// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the server is told of the updates a device needs and has.

use signing::sha256;
use updates::{Classification, Found, Kb, State, Update, UpdateId};
use wire::{
    DeviceUpdate, MAX_PART_BYTES, Message as _, UpdateClassification, UpdateDetails, UpdateRef,
    UpdateReportHash, UpdateReportPart, device_update,
};

const CLASSIFICATIONS: [(Classification, UpdateClassification); 8] = [
    (
        Classification::SecurityUpdates,
        UpdateClassification::SecurityUpdates,
    ),
    (
        Classification::CriticalUpdates,
        UpdateClassification::CriticalUpdates,
    ),
    (Classification::Updates, UpdateClassification::Updates),
    (Classification::Drivers, UpdateClassification::Drivers),
    (
        Classification::FeaturePacks,
        UpdateClassification::FeaturePacks,
    ),
    (
        Classification::UpdateRollups,
        UpdateClassification::UpdateRollups,
    ),
    (Classification::Tools, UpdateClassification::Tools),
    (
        Classification::FeatureUpdates,
        UpdateClassification::FeatureUpdates,
    ),
];

pub fn details(u: &Update) -> UpdateDetails {
    let classification = CLASSIFICATIONS
        .iter()
        .find(|(ours, _)| *ours == u.classification)
        .map_or(UpdateClassification::Updates, |(_, theirs)| *theirs);
    UpdateDetails {
        update: Some(UpdateRef {
            id: u.id.id.clone(),
            revision: u.id.revision,
        }),
        kb: u.kb.map_or(0, |kb| kb.0),
        title: u.title.clone(),
        classification: classification.into(),
        severity: u.severity.clone(),
        released_at: u.released.unwrap_or(0),
        size_bytes: u.size,
        needs_restart: u.needs_restart,
        support_url: u.support_url.clone(),
    }
}

pub fn update(found: &Found) -> DeviceUpdate {
    DeviceUpdate {
        details: Some(details(&found.update)),
        state: match found.state {
            State::Needed => device_update::State::Needed,
            State::RestartNeeded => device_update::State::RestartNeeded,
            State::Installed => device_update::State::Installed,
        }
        .into(),
    }
}

/// The other way around, for what is on the disk.
pub fn read(update: &DeviceUpdate) -> Option<Found> {
    let d = update.details.as_ref()?;
    let id = d.update.as_ref()?;
    let (classification, _) = CLASSIFICATIONS
        .iter()
        .find(|(_, theirs)| *theirs == d.classification())?;
    Some(Found {
        update: Update {
            id: UpdateId {
                id: id.id.clone(),
                revision: id.revision,
            },
            kb: (d.kb > 0).then_some(Kb(d.kb)),
            title: d.title.clone(),
            classification: *classification,
            severity: d.severity.clone(),
            released: (d.released_at != 0).then_some(d.released_at),
            size: d.size_bytes,
            needs_restart: d.needs_restart,
            support_url: d.support_url.clone(),
        },
        state: match update.state() {
            device_update::State::Needed => State::Needed,
            device_update::State::RestartNeeded => State::RestartNeeded,
            device_update::State::Installed => State::Installed,
            device_update::State::Unspecified => return None,
        },
        // Fetching it again takes a moment if it is there.
        downloaded: false,
    })
}

/// The list, ready to be sent.
#[derive(Debug, Clone)]
pub struct Report {
    sha256: Vec<u8>,
    updates: Vec<DeviceUpdate>,
}

impl Report {
    pub fn new(found: &[Found]) -> Self {
        let mut updates: Vec<DeviceUpdate> = found.iter().map(update).collect();
        let key = |u: &DeviceUpdate| {
            u.details
                .as_ref()
                .and_then(|d| d.update.clone())
                .map(|r| (r.id, r.revision))
        };
        updates.sort_by_cached_key(key);
        let mut bytes = Vec::new();
        for u in &updates {
            bytes.extend(u.encode_length_delimited_to_vec());
        }
        Self {
            sha256: sha256(&bytes).to_vec(),
            updates,
        }
    }

    pub fn hash(&self) -> UpdateReportHash {
        UpdateReportHash {
            sha256: self.sha256.clone(),
        }
    }

    pub fn parts(&self) -> Vec<UpdateReportPart> {
        let mut parts = vec![UpdateReportPart {
            sha256: self.sha256.clone(),
            ..UpdateReportPart::default()
        }];
        let mut size = 0;
        for u in &self.updates {
            let length = u.encoded_len() + 8;
            if size + length > MAX_PART_BYTES && size > 0 {
                parts.push(UpdateReportPart {
                    sha256: self.sha256.clone(),
                    index: u32::try_from(parts.len()).unwrap_or(u32::MAX),
                    ..UpdateReportPart::default()
                });
                size = 0;
            }
            size += length;
            if let Some(part) = parts.last_mut() {
                part.updates.push(u.clone());
            }
        }
        if let Some(part) = parts.last_mut() {
            part.last = true;
        }
        parts
    }
}
