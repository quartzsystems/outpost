// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Managed devices, what their agents report, and the tokens they enroll with.

use std::{fmt, str::FromStr};

use time::OffsetDateTime;

use crate::{
    CompanyId, DeviceId, DevicePolicy, EnrollmentTokenId, RemoteDesktop, Severity, SiteId,
    ValidationError,
};

/// The longest friendly name, in characters.
pub const MAX_FRIENDLY_NAME_CHARS: usize = 100;
/// How long an enrollment token lasts unless told otherwise, in days.
pub const DEFAULT_TOKEN_DAYS: u16 = 7;
/// The longest an enrollment token may last, in days.
pub const MAX_TOKEN_DAYS: u16 = 365;
const MAX_TOKEN_NAME_CHARS: usize = 100;

macro_rules! text_enum {
    ($(#[$doc:meta])* $name:ident($what:literal) { $($(#[$vdoc:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
        // The same as the texts below.
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$vdoc])* $variant),+ }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = ValidationError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(ValidationError::new($what, format!("unknown value '{s}'"))),
                }
            }
        }
    };
}

pub(crate) use text_enum;

text_enum!(
    /// The operating systems agents run on.
    OsFamily("os_family") { Windows = "windows", Macos = "macos", Linux = "linux" }
);
text_enum!(
    /// In everything but its virtual machines a hypervisor is a server.
    DeviceType("device_type") {
        Desktop = "desktop",
        Server = "server",
        Hypervisor = "hypervisor",
    }
);
text_enum!(
    /// A device's two agents.
    AgentKind("agent") {
        /// `outpost-agent`.
        Rmm = "rmm",
        /// `outpost-remote-agent`.
        Remote = "remote",
    }
);

/// What `outpost-agent` reports about its device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFacts {
    pub host_name: String,
    pub os_family: OsFamily,
    pub os_name: String,
    pub os_version: String,
    pub arch: String,
    pub device_type: DeviceType,
    pub is_virtual: bool,
    pub last_user: Option<String>,
    pub last_restart: Option<OffsetDateTime>,
}

/// At most `max` characters, without control characters: what a device says
/// is shown to people and stored, never trusted.
fn clean(value: &str, max: usize) -> String {
    let kept: String = value.chars().filter(|c| !c.is_control()).collect();
    kept.trim().chars().take(max).collect()
}

impl DeviceFacts {
    /// The facts in a form that can be stored. A device without a host name
    /// is called `unknown`.
    #[must_use]
    pub fn normalize(self) -> Self {
        let host_name = clean(&self.host_name, 255);
        Self {
            host_name: if host_name.is_empty() {
                "unknown".to_owned()
            } else {
                host_name
            },
            os_name: clean(&self.os_name, 100),
            os_version: clean(&self.os_version, 100),
            arch: clean(&self.arch, 32),
            last_user: self
                .last_user
                .map(|u| clean(&u, 255))
                .filter(|u| !u.is_empty()),
            ..self
        }
    }

    /// The first friendly name of a device with these facts.
    pub fn first_friendly_name(&self) -> String {
        self.host_name
            .chars()
            .take(MAX_FRIENDLY_NAME_CHARS)
            .collect()
    }
}

/// Checks and trims a friendly name.
pub fn friendly_name(name: &str) -> Result<String, ValidationError> {
    named("friendly_name", name, MAX_FRIENDLY_NAME_CHARS)
}

fn named(field: &'static str, value: &str, max: usize) -> Result<String, ValidationError> {
    let value = value.trim();
    let len = value.chars().count();
    if len == 0 || len > max || value.chars().any(char::is_control) {
        return Err(ValidationError::new(
            field,
            format!("must be 1 to {max} characters"),
        ));
    }
    Ok(value.to_owned())
}

/// When one of a device's agents was seen, and its version.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentSeen {
    pub version: Option<String>,
    pub first_seen_at: Option<OffsetDateTime>,
    pub last_seen_at: Option<OffsetDateTime>,
}

/// A managed device, with the names of its company and site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub short_id: i64,
    pub company_id: CompanyId,
    pub company_short_id: i64,
    pub company_name: String,
    pub site_id: SiteId,
    pub site_name: String,
    pub friendly_name: String,
    pub facts: DeviceFacts,
    pub rmm: AgentSeen,
    pub remote: AgentSeen,
    /// Whether its screen can be shown.
    pub remote_desktop: RemoteDesktop,
    /// The address its agents last connected from.
    pub last_ip: Option<String>,
    /// How far its clock was ahead of the server's when it last connected, in
    /// seconds; negative when behind.
    pub clock_offset: Option<i32>,
    pub policy: DevicePolicy,
    pub patching: DevicePatching,
    pub open_alerts: i64,
    /// Of its open alerts.
    pub worst_alert: Option<Severity>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
    /// Why, unless a person archived it.
    pub archive_reason: Option<String>,
    /// The order to remove Outpost from it that waits or failed.
    pub uninstall: Option<DeviceUninstall>,
}

/// An order to remove Outpost from a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceUninstall {
    pub ordered_at: OffsetDateTime,
    /// Who ordered it.
    pub user_name: String,
    /// Why it failed; `None` while it waits for the device.
    pub failure: Option<String>,
}

/// How a device stands with the updates of its system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevicePatching {
    /// Whether Outpost can work with them; `None` until the device said.
    pub available: Option<bool>,
    /// Of the updates its policy covers.
    pub installed: i32,
    pub pending: i32,
    pub missing: i32,
    pub restart_pending_since: Option<OffsetDateTime>,
    pub assessed_at: Option<OffsetDateTime>,
}

impl DevicePatching {
    /// How many percent of the updates its policy covers it has: 100 only
    /// with all of them, `None` if there are none.
    pub fn compliance(&self) -> Option<i32> {
        let all = i64::from(self.installed) + i64::from(self.pending) + i64::from(self.missing);
        (i64::from(self.installed) * 100)
            .checked_div(all)
            .and_then(|p| i32::try_from(p).ok())
    }
}

/// Validated input for an enrollment token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEnrollmentToken {
    pub name: String,
    pub expires_in_days: u16,
    /// `None`: any number of uses.
    pub max_uses: Option<i32>,
}

impl NewEnrollmentToken {
    pub fn new(
        name: Option<&str>,
        expires_in_days: Option<u16>,
        max_uses: Option<i32>,
    ) -> Result<Self, ValidationError> {
        let expires_in_days = expires_in_days.unwrap_or(DEFAULT_TOKEN_DAYS);
        if !(1..=MAX_TOKEN_DAYS).contains(&expires_in_days) {
            return Err(ValidationError::new(
                "expires_in_days",
                format!("must be 1 to {MAX_TOKEN_DAYS}"),
            ));
        }
        if max_uses.is_some_and(|n| n < 1) {
            return Err(ValidationError::new("max_uses", "must be at least 1"));
        }
        Ok(Self {
            name: named(
                "name",
                name.unwrap_or("Download Agent"),
                MAX_TOKEN_NAME_CHARS,
            )?,
            expires_in_days,
            max_uses,
        })
    }
}

/// A stored enrollment token: never the token itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentToken {
    pub id: EnrollmentTokenId,
    pub company_id: CompanyId,
    pub company_name: String,
    pub site_id: SiteId,
    pub site_name: String,
    pub name: String,
    pub expires_at: OffsetDateTime,
    pub max_uses: Option<i32>,
    pub uses: i32,
    pub created_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_are_made_storable() {
        let facts = DeviceFacts {
            host_name: " ws\0-1\n ".to_owned(),
            os_family: OsFamily::Linux,
            os_name: "x".repeat(500),
            os_version: String::new(),
            arch: "x86_64".to_owned(),
            device_type: DeviceType::Server,
            is_virtual: false,
            last_user: Some("  ".to_owned()),
            last_restart: None,
        };
        let f = facts.clone().normalize();
        assert_eq!(f.host_name, "ws-1");
        assert_eq!(f.os_name.len(), 100);
        assert_eq!(f.last_user, None);
        let nameless = DeviceFacts {
            host_name: "\u{7}".to_owned(),
            ..facts
        };
        assert_eq!(nameless.normalize().host_name, "unknown");
    }

    #[test]
    fn tokens_have_defaults_and_limits() {
        let t = NewEnrollmentToken::new(None, None, None).unwrap();
        assert_eq!((t.expires_in_days, t.max_uses), (7, None));
        assert!(NewEnrollmentToken::new(Some(" "), None, None).is_err());
        assert!(NewEnrollmentToken::new(None, Some(0), None).is_err());
        assert!(NewEnrollmentToken::new(None, Some(365), None).is_ok());
        assert!(NewEnrollmentToken::new(None, Some(366), None).is_err());
        assert!(NewEnrollmentToken::new(None, None, Some(0)).is_err());
    }

    #[test]
    fn enums_round_trip() {
        for v in [OsFamily::Windows, OsFamily::Macos, OsFamily::Linux] {
            assert_eq!(v.as_str().parse::<OsFamily>().unwrap(), v);
        }
        assert!("beos".parse::<OsFamily>().is_err());
        assert_eq!(friendly_name("  Front desk ").unwrap(), "Front desk");
        assert!(friendly_name(&"x".repeat(101)).is_err());
    }
}
