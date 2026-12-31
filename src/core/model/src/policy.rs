// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies: what is checked on a device, which features it has, and how it is
//! kept up to date.
//!
//! A policy is of one kind. A [`Package`](crate::Package) bundles one of each,
//! and a device takes its policies from its site's package.

use std::{collections::HashSet, fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    CheckId, CommunicatorSettings, PackageId, PolicyId, ValidationError, device::text_enum,
};

const MAX_NAME_CHARS: usize = 100;
const MAX_DESCRIPTION_CHARS: usize = 500;
/// The most checks in one policy.
pub const MAX_CHECKS: usize = 50;
/// The most volumes one check names.
const MAX_VOLUMES: usize = 20;
const MAX_VOLUME_CHARS: usize = 255;
const MAX_SERVICE_CHARS: usize = 256;
/// The longest a load may have to last, in minutes: a day.
const MAX_LOAD_MINUTES: u32 = 24 * 60;
/// The longest a device may be away, in minutes: a week.
const MAX_OFFLINE_MINUTES: u32 = 7 * 24 * 60;
/// The longest an update may be missing or a restart pending: a year.
const MAX_DAYS: u32 = 365;

text_enum!(
    /// How bad it is when a check fails.
    #[derive(PartialOrd, Ord)]
    Severity("severity") { Warning = "warning", Critical = "critical" }
);
text_enum!(
    /// What a policy is about.
    #[derive(PartialOrd, Ord)]
    PolicyKind("kind") {
        /// Checks and features, for every device.
        Endpoint = "endpoint",
        /// Updates, for devices whose type is Desktop.
        DesktopUpdates = "desktop_updates",
        /// Updates, for devices whose type is Server.
        ServerUpdates = "server_updates",
        /// The tray icon and what a remote session asks, for every device.
        Communicator = "communicator",
    }
);

/// How little free space is too little.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeSpace {
    Percent(u32),
    /// In units of 2^30 bytes.
    Gigabytes(u32),
}

/// The volumes a check looks at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Volumes {
    All,
    /// The one the system starts from.
    System,
    Named(Vec<String>),
}

/// The devices a check is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckedDevices {
    All,
    Desktops,
    Servers,
}

/// What is checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckKind {
    Cpu {
        percent: u32,
        minutes: u32,
    },
    Memory {
        percent: u32,
        minutes: u32,
    },
    Disk {
        free: FreeSpace,
        volumes: Volumes,
    },
    /// A Windows service or systemd unit; not checked where it has no name.
    Service {
        windows: Option<String>,
        linux: Option<String>,
    },
    /// The only one the server runs.
    Offline {
        minutes: u32,
        devices: CheckedDevices,
    },
    /// An update that should have been installed is still missing.
    UpdatesMissing {
        days: u32,
    },
    RestartPending {
        days: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// Stays the same while the check is edited: its alerts follow it.
    pub id: CheckId,
    pub name: String,
    pub severity: Severity,
    pub enabled: bool,
    #[serde(flatten)]
    pub kind: CheckKind,
}

/// What an Endpoint policy says, stored as one JSON document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicySettings {
    /// Of the document's form.
    format: u32,
    pub checks: Vec<Check>,
    /// Alerts of these checks may send e-mail.
    pub email: bool,
    pub remote_access: bool,
    /// Whether tasks run.
    pub scripts: bool,
    /// Whether terminals open.
    pub terminal: bool,
}

/// The features a policy switches on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyFeatures {
    pub remote_access: bool,
    pub scripts: bool,
    pub terminal: bool,
}

fn within(field: &'static str, value: u32, min: u32, max: u32) -> Result<(), ValidationError> {
    if (min..=max).contains(&value) {
        return Ok(());
    }
    Err(ValidationError::new(
        field,
        format!("must be {min} to {max}"),
    ))
}

fn text(field: &'static str, value: &str, max: usize) -> Result<String, ValidationError> {
    let value = value.trim();
    let chars = value.chars().count();
    if chars == 0 || chars > max || value.chars().any(char::is_control) {
        return Err(ValidationError::new(
            field,
            format!("must be 1 to {max} characters"),
        ));
    }
    Ok(value.to_owned())
}

/// A service's name, or `None` for an empty one. It becomes an argument of
/// the system's tools, so it cannot look like an option.
fn service(value: Option<String>, allowed: &str) -> Result<Option<String>, ValidationError> {
    let Some(value) = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let fine = |c: char| c.is_ascii_alphanumeric() || allowed.contains(c);
    if value.len() > MAX_SERVICE_CHARS || value.starts_with('-') || !value.chars().all(fine) {
        return Err(ValidationError::new("service", "is not a service's name"));
    }
    Ok(Some(value))
}

impl Volumes {
    fn normalize(self) -> Result<Self, ValidationError> {
        let Self::Named(names) = self else {
            return Ok(self);
        };
        let names = names
            .iter()
            .map(|n| text("volumes", n, MAX_VOLUME_CHARS))
            .collect::<Result<Vec<_>, _>>()?;
        if names.is_empty() || names.len() > MAX_VOLUMES {
            return Err(ValidationError::new(
                "volumes",
                format!("must name 1 to {MAX_VOLUMES} volumes"),
            ));
        }
        Ok(Self::Named(names))
    }
}

impl CheckKind {
    fn normalize(self) -> Result<Self, ValidationError> {
        Ok(match self {
            Self::Cpu { percent, minutes } | Self::Memory { percent, minutes } => {
                within("percent", percent, 1, 99)?;
                within("minutes", minutes, 1, MAX_LOAD_MINUTES)?;
                self
            }
            Self::Disk { free, volumes } => {
                match free {
                    FreeSpace::Percent(p) => within("free", p, 1, 99)?,
                    FreeSpace::Gigabytes(g) => within("free", g, 1, 1_000_000)?,
                }
                Self::Disk {
                    free,
                    volumes: volumes.normalize()?,
                }
            }
            Self::Service { windows, linux } => {
                let windows = service(windows, " _.$-()")?;
                let linux = service(linux, ":_.\\@-")?;
                if windows.is_none() && linux.is_none() {
                    return Err(ValidationError::new(
                        "service",
                        "needs a name on Windows or on Linux",
                    ));
                }
                Self::Service { windows, linux }
            }
            Self::Offline { minutes, .. } => {
                within("minutes", minutes, 1, MAX_OFFLINE_MINUTES)?;
                self
            }
            Self::UpdatesMissing { days } | Self::RestartPending { days } => {
                within("days", days, 1, MAX_DAYS)?;
                self
            }
        })
    }
}

impl PolicySettings {
    pub const FORMAT: u32 = 1;

    /// Checks everything and puts it in its stored form.
    pub fn new(
        checks: Vec<Check>,
        email: bool,
        features: PolicyFeatures,
    ) -> Result<Self, ValidationError> {
        if checks.len() > MAX_CHECKS {
            return Err(ValidationError::new(
                "checks",
                format!("must be at most {MAX_CHECKS}"),
            ));
        }
        let mut seen = HashSet::new();
        let checks = checks
            .into_iter()
            .map(|c| {
                if !seen.insert(c.id) {
                    return Err(ValidationError::new("checks", "two have the same id"));
                }
                Ok(Check {
                    name: text("name", &c.name, MAX_NAME_CHARS)?,
                    kind: c.kind.normalize()?,
                    ..c
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            format: Self::FORMAT,
            checks,
            email,
            remote_access: features.remote_access,
            scripts: features.scripts,
            terminal: features.terminal,
        })
    }

    /// Those that are switched on.
    pub fn enabled(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| c.enabled)
    }
}

impl From<patching::Wrong> for ValidationError {
    fn from(w: patching::Wrong) -> Self {
        Self::new(w.field, w.detail)
    }
}

/// What a policy says, by its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyContent {
    Endpoint(PolicySettings),
    DesktopUpdates(patching::Settings),
    ServerUpdates(patching::Settings),
    Communicator(CommunicatorSettings),
}

impl PolicyContent {
    pub const fn kind(&self) -> PolicyKind {
        match self {
            Self::Endpoint(_) => PolicyKind::Endpoint,
            Self::DesktopUpdates(_) => PolicyKind::DesktopUpdates,
            Self::ServerUpdates(_) => PolicyKind::ServerUpdates,
            Self::Communicator(_) => PolicyKind::Communicator,
        }
    }

    /// Of an Endpoint policy.
    pub const fn endpoint(&self) -> Option<&PolicySettings> {
        match self {
            Self::Endpoint(s) => Some(s),
            _ => None,
        }
    }

    /// Of an update policy.
    pub const fn updates(&self) -> Option<&patching::Settings> {
        match self {
            Self::DesktopUpdates(s) | Self::ServerUpdates(s) => Some(s),
            Self::Endpoint(_) | Self::Communicator(_) => None,
        }
    }

    /// Of a Communicator policy.
    pub const fn communicator(&self) -> Option<&CommunicatorSettings> {
        match self {
            Self::Communicator(s) => Some(s),
            _ => None,
        }
    }

    /// The document that is stored.
    pub fn to_json(&self) -> Result<serde_json::Value, serde_json::Error> {
        match self {
            Self::Endpoint(s) => serde_json::to_value(s),
            Self::DesktopUpdates(s) | Self::ServerUpdates(s) => serde_json::to_value(s),
            Self::Communicator(s) => serde_json::to_value(s),
        }
    }

    pub fn from_json(
        kind: PolicyKind,
        value: serde_json::Value,
    ) -> Result<Self, serde_json::Error> {
        Ok(match kind {
            PolicyKind::Endpoint => Self::Endpoint(serde_json::from_value(value)?),
            PolicyKind::DesktopUpdates => Self::DesktopUpdates(serde_json::from_value(value)?),
            PolicyKind::ServerUpdates => Self::ServerUpdates(serde_json::from_value(value)?),
            PolicyKind::Communicator => Self::Communicator(serde_json::from_value(value)?),
        })
    }
}

/// A name and a description, as policies, packages and groups have them.
pub(crate) fn labels(name: &str, description: &str) -> Result<(String, String), ValidationError> {
    let description = description.trim();
    if description.chars().count() > MAX_DESCRIPTION_CHARS || description.contains('\0') {
        return Err(ValidationError::new(
            "description",
            format!("must be at most {MAX_DESCRIPTION_CHARS} characters"),
        ));
    }
    Ok((text("name", name, MAX_NAME_CHARS)?, description.to_owned()))
}

/// Validated input for a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyInput {
    pub name: String,
    pub description: String,
    pub content: PolicyContent,
}

impl PolicyInput {
    pub fn new(
        name: &str,
        description: &str,
        content: PolicyContent,
    ) -> Result<Self, ValidationError> {
        let (name, description) = labels(name, description)?;
        Ok(Self {
            name,
            description,
            content,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub id: PolicyId,
    pub short_id: i64,
    pub name: String,
    pub description: String,
    pub content: PolicyContent,
    /// Different for every edit of every policy, and larger than before.
    pub version: i64,
    /// The Endpoint policy of packages that name none.
    pub is_default: bool,
    /// The one every instance has. It cannot be deleted.
    pub is_built_in: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// A policy or package, for whoever wants to look at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named<Id> {
    pub id: Id,
    pub short_id: i64,
    pub name: String,
}

/// The package and policies that apply to a device, and what its agents say
/// of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePolicy {
    /// The Endpoint policy.
    pub policy: Named<PolicyId>,
    pub version: i64,
    /// The update policy for its type, if the package has one.
    pub updates: Option<Named<PolicyId>>,
    /// The Communicator policy, if the package has one.
    pub communicator: Option<Named<PolicyId>>,
    /// Why the device shows no icon in the tray although it should.
    pub tray_problem: String,
    pub package: Named<PackageId>,
    /// Its site has none of its own: this is the instance's default.
    pub package_is_default: bool,
    /// The version `outpost-agent` runs.
    pub rmm_version: Option<i64>,
    /// The version `outpost-remote-agent` runs.
    pub remote_version: Option<i64>,
    /// Remote Access as `outpost-remote-agent` has it.
    pub remote_access: Option<bool>,
    /// Whether the policy lets terminals open.
    pub terminal: bool,
}

/// Validated input for a package. A slot without a policy: the default
/// Endpoint policy applies, devices of that type are not patched, or nothing
/// is shown on them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInput {
    pub name: String,
    pub description: String,
    pub endpoint: Option<PolicyId>,
    pub desktop_updates: Option<PolicyId>,
    pub server_updates: Option<PolicyId>,
    pub communicator: Option<PolicyId>,
}

impl PackageInput {
    /// With every slot empty.
    pub fn new(name: &str, description: &str) -> Result<Self, ValidationError> {
        let (name, description) = labels(name, description)?;
        Ok(Self {
            name,
            description,
            endpoint: None,
            desktop_updates: None,
            server_updates: None,
            communicator: None,
        })
    }

    /// The slots that hold a policy, by the kind each must be of.
    pub fn slots(&self) -> impl Iterator<Item = (PolicyKind, PolicyId)> {
        [
            (PolicyKind::Endpoint, self.endpoint),
            (PolicyKind::DesktopUpdates, self.desktop_updates),
            (PolicyKind::ServerUpdates, self.server_updates),
            (PolicyKind::Communicator, self.communicator),
        ]
        .into_iter()
        .filter_map(|(kind, id)| Some((kind, id?)))
    }
}

/// A policy of each kind, for the sites it is assigned to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub id: PackageId,
    pub short_id: i64,
    pub name: String,
    pub description: String,
    pub endpoint: Option<Named<PolicyId>>,
    pub desktop_updates: Option<Named<PolicyId>>,
    pub server_updates: Option<Named<PolicyId>>,
    pub communicator: Option<Named<PolicyId>>,
    /// Applies to every site that has none of its own.
    pub is_default: bool,
    /// The one every instance has. It cannot be deleted.
    pub is_built_in: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// The most addresses alerts are mailed to.
const MAX_RECIPIENTS: usize = 50;
/// How long measurements are kept, in days.
pub const HISTORY_DAYS_RANGE: std::ops::RangeInclusive<u16> = 1..=365;

/// The `alerts` settings: who is told, of what, and how long measurements
/// are kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    /// E-mail addresses.
    pub recipients: Vec<String>,
    /// Alerts this bad are mailed.
    pub severities: Vec<Severity>,
    pub history_days: u16,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            recipients: Vec::new(),
            severities: vec![Severity::Critical],
            history_days: 30,
        }
    }
}

impl AlertSettings {
    pub fn normalize(mut self) -> Result<Self, ValidationError> {
        let mut recipients: Vec<String> = Vec::new();
        for r in &self.recipients {
            let address = crate::Email::parse(r).map_err(|_| {
                ValidationError::new("recipients", format!("'{r}' is not an e-mail address"))
            })?;
            if !recipients.iter().any(|r| r == address.as_str()) {
                recipients.push(address.as_str().to_owned());
            }
        }
        if recipients.len() > MAX_RECIPIENTS {
            return Err(ValidationError::new(
                "recipients",
                format!("must be at most {MAX_RECIPIENTS}"),
            ));
        }
        if !HISTORY_DAYS_RANGE.contains(&self.history_days) {
            return Err(ValidationError::new(
                "history_days",
                format!(
                    "must be {} to {}",
                    HISTORY_DAYS_RANGE.start(),
                    HISTORY_DAYS_RANGE.end()
                ),
            ));
        }
        self.recipients = recipients;
        self.severities.sort_unstable();
        self.severities.dedup();
        Ok(self)
    }
}

/// How long what tasks printed is kept unless told otherwise, in days.
const OUTPUT_DAYS: u16 = 90;

/// The `tasks` settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskSettings {
    /// How many days the output of a run is kept; the run itself stays.
    pub output_days: u16,
}

impl Default for TaskSettings {
    fn default() -> Self {
        Self {
            output_days: OUTPUT_DAYS,
        }
    }
}

impl TaskSettings {
    pub fn normalize(self) -> Result<Self, ValidationError> {
        within("output_days", self.output_days.into(), 1, 3650)?;
        Ok(self)
    }
}

/// The id of a check that has none yet.
pub fn check_id(given: Option<Uuid>) -> CheckId {
    given.map_or_else(CheckId::new, CheckId::from_uuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEATURES: PolicyFeatures = PolicyFeatures {
        remote_access: true,
        scripts: true,
        terminal: true,
    };

    fn check(kind: CheckKind) -> Check {
        Check {
            id: CheckId::new(),
            name: " C ".into(),
            severity: Severity::Warning,
            enabled: true,
            kind,
        }
    }

    fn settings(kind: CheckKind) -> Result<PolicySettings, ValidationError> {
        PolicySettings::new(vec![check(kind)], true, FEATURES)
    }

    #[test]
    fn limits_are_checked() {
        let cpu = |percent, minutes| settings(CheckKind::Cpu { percent, minutes }).is_ok();
        assert!(cpu(90, 15) && cpu(1, 1) && cpu(99, 1440));
        assert!(!cpu(0, 15) && !cpu(100, 15) && !cpu(90, 0) && !cpu(90, 1441));
        let missing = |days| settings(CheckKind::UpdatesMissing { days }).is_ok();
        assert!(missing(1) && missing(365) && !missing(0) && !missing(366));
        let named = |names: &[&str]| {
            settings(CheckKind::Disk {
                free: FreeSpace::Gigabytes(5),
                volumes: Volumes::Named(names.iter().map(|n| (*n).to_owned()).collect()),
            })
            .is_ok()
        };
        assert!(named(&["D:", "/var"]) && !named(&[]) && !named(&[" "]));
    }

    #[test]
    fn a_service_name_is_no_option_and_no_command() {
        let unit = |name: &str| {
            settings(CheckKind::Service {
                windows: None,
                linux: Some(name.into()),
            })
            .is_ok()
        };
        assert!(unit("nginx") && unit("getty@tty1.service") && unit(" cron "));
        for bad in ["", "-H evil", "--help", "a b", "a;b", "$(id)"] {
            assert!(!unit(bad), "{bad}");
        }
    }

    #[test]
    fn the_document_reads_as_it_was_written() {
        let s = settings(CheckKind::Disk {
            free: FreeSpace::Percent(10),
            volumes: Volumes::System,
        })
        .unwrap();
        assert_eq!(s.checks[0].name, "C");
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["checks"][0]["kind"], "disk");
        assert_eq!(json["checks"][0]["free"]["percent"], 10);
        assert_eq!(json["checks"][0]["volumes"], "system");
        assert_eq!(serde_json::from_value::<PolicySettings>(json).unwrap(), s);
        let twice = vec![s.checks[0].clone(), s.checks[0].clone()];
        assert!(PolicySettings::new(twice, true, FEATURES).is_err());
    }

    #[test]
    fn alert_settings_keep_each_address_once() {
        let s = AlertSettings {
            recipients: vec!["Ops@Example.com".into(), "ops@example.com".into()],
            ..AlertSettings::default()
        };
        assert_eq!(s.normalize().unwrap().recipients, ["ops@example.com"]);
        let bad = AlertSettings {
            recipients: vec!["ops".into()],
            ..AlertSettings::default()
        };
        assert!(bad.normalize().is_err());
        let s: AlertSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            (s.history_days, s.severities),
            (30, vec![Severity::Critical])
        );
    }
}
