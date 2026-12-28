// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Exclusions: updates no policy installs on the devices they are assigned to.

use patching::Kb;
use time::OffsetDateTime;

use crate::{CompanyId, DeviceGroupId, DeviceId, ExclusionId, SiteId, UserId, ValidationError};

const MAX_NAME_CHARS: usize = 100;
const MAX_NOTE_CHARS: usize = 2000;
const MAX_KBS: usize = 500;
const MAX_TARGETS: usize = 2000;

/// What an exclusion is assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ExclusionTargetInput {
    Company(CompanyId),
    Site(SiteId),
    Group(DeviceGroupId),
    Device(DeviceId),
}

/// The same, as people see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionTarget {
    pub target: ExclusionTargetInput,
    pub name: String,
    /// The company it is, or is in; `None` for a group of all companies.
    pub company: Option<(CompanyId, String)>,
}

/// What a person decides about an exclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExclusionInput {
    pub name: String,
    pub note: String,
    pub kbs: Vec<Kb>,
    /// On all devices.
    pub everywhere: bool,
    pub targets: Vec<ExclusionTargetInput>,
}

impl ExclusionInput {
    pub fn new(
        name: &str,
        note: &str,
        kbs: &[String],
        everywhere: bool,
        mut targets: Vec<ExclusionTargetInput>,
    ) -> Result<Self, ValidationError> {
        let (name, note) = (name.trim(), note.trim());
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(ValidationError::new("name", "must be 1 to 100 characters"));
        }
        if note.chars().count() > MAX_NOTE_CHARS {
            return Err(ValidationError::new(
                "note",
                "must be at most 2,000 characters",
            ));
        }
        let mut kbs = kbs
            .iter()
            .map(|kb| kb.parse())
            .collect::<Result<Vec<Kb>, patching::Wrong>>()?;
        kbs.sort_unstable();
        kbs.dedup();
        if kbs.is_empty() || kbs.len() > MAX_KBS {
            return Err(ValidationError::new("kbs", "must be 1 to 500 KB numbers"));
        }
        targets.sort_unstable();
        targets.dedup();
        if everywhere && !targets.is_empty() {
            return Err(ValidationError::new(
                "targets",
                "must be empty for all companies",
            ));
        }
        if targets.len() > MAX_TARGETS {
            return Err(ValidationError::new("targets", "must be at most 2,000"));
        }
        Ok(Self {
            name: name.to_owned(),
            note: note.to_owned(),
            kbs,
            everywhere,
            targets,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exclusion {
    pub id: ExclusionId,
    pub short_id: i64,
    pub name: String,
    pub note: String,
    pub kbs: Vec<Kb>,
    pub everywhere: bool,
    /// By name, companies first, then sites, groups and devices.
    pub targets: Vec<ExclusionTarget>,
    pub created_by: (UserId, String),
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn numbers_may_be_typed_in_many_ways() {
        let kbs = ["KB5034441".into(), " 5034441".into(), "kb 890830".into()];
        let input = ExclusionInput::new(" Printers ", "", &kbs, true, vec![]).unwrap();
        assert_eq!(input.name, "Printers");
        assert_eq!(input.kbs, [Kb(890_830), Kb(5_034_441)]);
        for (name, kbs) in [("", &kbs[..]), ("x", &[]), ("x", &["KB12".to_owned()][..])] {
            assert!(ExclusionInput::new(name, "", kbs, true, vec![]).is_err());
        }
        let target = vec![ExclusionTargetInput::Device(DeviceId::new())];
        assert!(ExclusionInput::new("x", "", &kbs, true, target.clone()).is_err());
        assert!(ExclusionInput::new("x", "", &kbs, false, target).is_ok());
    }
}
