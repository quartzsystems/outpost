// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Typed identifiers. All are UUIDv7, generated in the application, so they sort
//! by creation time and make good cursor keys.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A new, time-ordered identifier.
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub const fn from_uuid(id: Uuid) -> Self {
                Self(id)
            }

            pub const fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }

        impl From<$name> for Uuid {
            fn from(id: $name) -> Uuid {
                id.0
            }
        }
    };
}

id_type!(
    /// Identifies a user account.
    UserId
);
id_type!(
    /// Identifies a view of the tables of devices.
    DeviceViewId
);
id_type!(
    /// Identifies an order to remove Outpost from a device.
    UninstallId
);
id_type!(
    /// Identifies a client company (a tenant).
    CompanyId
);
id_type!(
    /// Identifies a browser session.
    SessionId
);
id_type!(
    /// Identifies an audit log entry.
    AuditId
);
id_type!(
    /// Identifies a task.
    TaskId
);
id_type!(
    /// Identifies a version of a task.
    TaskVersionId
);
id_type!(
    /// Identifies one request to run a task on some devices.
    JobId
);
id_type!(
    /// Identifies a job on one device.
    RunId
);
id_type!(
    /// Identifies a scheduled task.
    ScheduledTaskId
);
id_type!(
    /// Identifies a terminal session.
    TerminalSessionId
);
id_type!(
    /// Identifies a remote desktop session.
    RemoteSessionId
);
id_type!(
    /// Identifies an update of an operating system.
    UpdateId
);
id_type!(
    /// Identifies one attempt to install an update on a device.
    InstallId
);
id_type!(
    /// Identifies an exclusion of updates.
    ExclusionId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_v7_and_time_ordered() {
        let a = CompanyId::new();
        let b = CompanyId::new();
        assert_eq!(a.as_uuid().get_version_num(), 7);
        assert!(a < b);
    }

    #[test]
    fn ids_round_trip_through_strings_and_json() {
        let id = UserId::new();
        assert_eq!(id.to_string().parse::<UserId>().unwrap(), id);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{id}\""));
        assert_eq!(serde_json::from_str::<UserId>(&json).unwrap(), id);
    }
}
id_type!(
    /// Identifies a group of devices.
    DeviceGroupId
);
id_type!(
    /// Identifies a custom role.
    RoleId
);
id_type!(
    /// Identifies a group of users.
    GroupId
);
id_type!(
    /// Identifies one of a company's sites.
    SiteId
);
id_type!(
    /// Identifies a managed device.
    DeviceId
);
id_type!(
    /// Identifies an enrollment token (not the token itself).
    EnrollmentTokenId
);
id_type!(
    /// Identifies a policy.
    PolicyId
);
id_type!(
    /// Identifies a package of policies.
    PackageId
);
id_type!(
    /// Identifies a check of a policy.
    CheckId
);
id_type!(
    /// Identifies an alert.
    AlertId
);
