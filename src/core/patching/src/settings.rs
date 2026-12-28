// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an update policy says.

use std::fmt;

use serde::{Deserialize, Serialize};
#[cfg(feature = "openapi")]
use utoipa::ToSchema;

use crate::schedule::{DayOfWeek, Repeat, Schedule};

/// Of the document's form.
pub const FORMAT: u32 = 1;

/// What is wrong with settings, and which of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrong {
    pub field: &'static str,
    pub detail: String,
}

impl Wrong {
    pub(crate) fn new(field: &'static str, detail: impl Into<String>) -> Self {
        Self {
            field,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.detail)
    }
}

impl std::error::Error for Wrong {}

/// What kind of update it is. Windows' definition updates and service packs
/// count as updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateClassification))]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    SecurityUpdates,
    CriticalUpdates,
    Updates,
    Drivers,
    FeaturePacks,
    UpdateRollups,
    Tools,
    FeatureUpdates,
}

impl Classification {
    /// In the order people see them.
    pub const ALL: [Self; 8] = [
        Self::SecurityUpdates,
        Self::CriticalUpdates,
        Self::Updates,
        Self::Drivers,
        Self::FeaturePacks,
        Self::UpdateRollups,
        Self::Tools,
        Self::FeatureUpdates,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SecurityUpdates => "security_updates",
            Self::CriticalUpdates => "critical_updates",
            Self::Updates => "updates",
            Self::Drivers => "drivers",
            Self::FeaturePacks => "feature_packs",
            Self::UpdateRollups => "update_rollups",
            Self::Tools => "tools",
            Self::FeatureUpdates => "feature_updates",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

/// What becomes of the updates of a classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateMode))]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Not even listed.
    DoNotDeploy,
    /// Listed, and left to a person.
    AssessmentOnly,
    /// Installed on a schedule.
    Deploy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateRule))]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub classification: Classification,
    pub mode: Mode,
    /// Its own deployment schedule; null for the policy's install schedule.
    /// Feature updates always have one.
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub schedule: Option<Schedule>,
}

/// What is set in Windows while automation is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateSystemConfiguration))]
#[serde(deny_unknown_fields)]
pub struct SystemConfiguration {
    /// Whether the person at the device can check for updates themselves.
    pub user_can_check: bool,
    /// Whether Windows also installs updates by itself.
    pub auto_update: bool,
    /// Whether Windows may restart by itself to finish updates.
    pub auto_reboot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateReboot))]
#[serde(deny_unknown_fields)]
pub struct Reboot {
    pub schedule: Schedule,
    pub skip_while_signed_in: bool,
}

/// Everything an update policy says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateSettings))]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Of this document: 1.
    pub format: u32,
    /// Enable Update Automation: without it nothing is done to the device.
    pub automation: bool,
    pub system: SystemConfiguration,
    /// One for each classification.
    pub rules: Vec<Rule>,
    pub download: Schedule,
    pub install: Schedule,
    pub reboot: Reboot,
}

impl Settings {
    /// What a new policy says, for servers or for desktops.
    pub fn new(servers: bool) -> Self {
        let schedule = |from: &str, to: &str| Schedule {
            repeat: if servers {
                Repeat::Weekly {
                    days: vec![DayOfWeek::Sunday],
                }
            } else {
                Repeat::Daily
            },
            from: from.into(),
            to: to.into(),
        };
        let install = schedule("01:00", "04:00");
        Self {
            format: FORMAT,
            automation: false,
            system: SystemConfiguration {
                user_can_check: true,
                auto_update: false,
                auto_reboot: false,
            },
            rules: Classification::ALL
                .into_iter()
                .map(|classification| Rule {
                    classification,
                    mode: match classification {
                        Classification::SecurityUpdates
                        | Classification::CriticalUpdates
                        | Classification::Updates
                        | Classification::UpdateRollups => Mode::Deploy,
                        _ => Mode::AssessmentOnly,
                    },
                    schedule: (classification == Classification::FeatureUpdates)
                        .then(|| install.clone()),
                })
                .collect(),
            download: Schedule {
                repeat: Repeat::Daily,
                from: "20:00".into(),
                to: "23:00".into(),
            },
            install,
            reboot: Reboot {
                schedule: schedule("04:00", "05:00"),
                skip_while_signed_in: !servers,
            },
        }
    }

    /// Whether these can be, and puts the rules in order.
    pub fn check(mut self) -> Result<Self, Wrong> {
        if self.format != FORMAT {
            return Err(Wrong::new("format", "must be 1"));
        }
        self.rules.sort_by_key(|r| r.classification);
        if !self
            .rules
            .iter()
            .map(|r| r.classification)
            .eq(Classification::ALL)
        {
            return Err(Wrong::new("rules", "must have each classification once"));
        }
        for rule in &self.rules {
            if let Some(schedule) = &rule.schedule {
                schedule.check("rules")?;
            } else if rule.classification == Classification::FeatureUpdates {
                return Err(Wrong::new("rules", "feature updates need their schedule"));
            }
        }
        self.download.check("download")?;
        self.install.check("install")?;
        self.reboot.schedule.check("reboot")?;
        Ok(self)
    }

    pub fn mode(&self, classification: Classification) -> Mode {
        self.rules
            .iter()
            .find(|r| r.classification == classification)
            .map_or(Mode::AssessmentOnly, |r| r.mode)
    }

    /// When updates of this classification are installed.
    pub fn installs(&self, classification: Classification) -> &Schedule {
        self.rules
            .iter()
            .find(|r| r.classification == classification)
            .and_then(|r| r.schedule.as_ref())
            .unwrap_or(&self.install)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_new_policy_is_off_and_can_be_saved() {
        for servers in [false, true] {
            let s = Settings::new(servers);
            assert!(!s.automation && s.system.user_can_check);
            assert!(!s.system.auto_update && !s.system.auto_reboot);
            assert_eq!(s.reboot.skip_while_signed_in, !servers);
            assert_eq!(s.clone().check().unwrap(), s);
            assert_eq!(s.mode(Classification::Updates), Mode::Deploy);
            assert_eq!(s.mode(Classification::Drivers), Mode::AssessmentOnly);
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        }
    }

    #[test]
    fn each_classification_is_there_once_and_feature_updates_have_a_schedule() {
        let good = Settings::new(false);
        let mut twice = good.clone();
        twice.rules[1].classification = Classification::SecurityUpdates;
        assert!(twice.check().is_err());
        let mut none = good.clone();
        none.rules[7].schedule = None;
        assert_eq!(none.check().unwrap_err().field, "rules");
        let mut shuffled = good.clone();
        shuffled.rules.reverse();
        assert_eq!(shuffled.check().unwrap(), good);

        let mut own = good;
        let mine = Schedule {
            repeat: Repeat::Daily,
            from: "12:00".into(),
            to: "13:00".into(),
        };
        own.rules[0].schedule = Some(mine.clone());
        assert_eq!(own.installs(Classification::SecurityUpdates), &mine);
        assert_eq!(own.installs(Classification::Updates), &own.install);
    }
}
