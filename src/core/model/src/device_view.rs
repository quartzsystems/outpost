// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The columns of a table of devices, and conditions on them.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::ValidationError;

const MAX_VALUE_CHARS: usize = 200;
/// Ten years, in hours.
const MAX_HOURS: i64 = 24 * 3650;

/// What a condition can ask of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Text,
    Number,
    Date,
    /// One of these.
    Choice(&'static [&'static str]),
    YesNo,
}

macro_rules! columns {
    ($($(#[$doc:meta])* $variant:ident $name:literal $kind:expr,)+) => {
        /// A column of a table of devices.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
        #[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
        #[serde(rename_all = "snake_case")]
        pub enum DeviceColumn { $($(#[$doc])* $variant),+ }

        impl DeviceColumn {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }

            pub const fn kind(self) -> ColumnKind {
                match self { $(Self::$variant => $kind),+ }
            }
        }
    };
}

use ColumnKind::{Choice, Date, Number, Text, YesNo};

columns! {
    /// Whether the device is online.
    Status "status" Choice(&["online", "offline"]),
    #[default]
    Name "name" Text,
    FriendlyName "friendly_name" Text,
    /// Whether a remote desktop session is open, or could be.
    Remote "remote" Choice(&["in_session", "online", "offline"]),
    DeviceType "device_type" Choice(&["desktop", "server", "virtual_desktop", "virtual_server"]),
    /// Sorted by name, then version.
    Os "os" Text,
    OsVersion "os_version" Text,
    LastUser "last_user" Text,
    LastRestart "last_restart" Date,
    LastSeen "last_seen" Date,
    AgentVersion "agent_version" Text,
    EnrolledOn "enrolled_on" Date,
    Company "company" Text,
    Site "site" Text,
    Groups "groups" Text,
    Manufacturer "manufacturer" Text,
    Model "model" Text,
    SerialNumber "serial_number" Text,
    Processor "processor" Text,
    /// In GB, like the next two.
    Memory "memory" Number,
    Storage "storage" Number,
    FreeStorage "free_storage" Number,
    IpAddresses "ip_addresses" Text,
    MacAddresses "mac_addresses" Text,
    /// How many are open. Sorted by the worst severity, then how many.
    Alerts "alerts" Number,
    /// In percent.
    Compliance "compliance" Number,
    Pending "pending" Number,
    Missing "missing" Number,
    /// Sorted by since when.
    RestartPending "restart_pending" YesNo,
    LastAssessed "last_assessed" Date,
    Package "package" Text,
    EndpointPolicy "endpoint_policy" Text,
    UpdatePolicy "update_policy" Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ViewOperator {
    // Of text.
    Is,
    IsNot,
    Contains,
    DoesNotContain,
    StartsWith,
    IsEmpty,
    IsNotEmpty,
    // Of numbers.
    Equal,
    NotEqual,
    Less,
    Greater,
    // Of dates. The first two take the moment their day begins, and are
    // about what is before and after that day.
    Before,
    After,
    LastHours,
    LastDays,
    Never,
    // Of choices.
    AnyOf,
    NoneOf,
    // Of yes and no.
    Yes,
    No,
}

/// A condition as people write it. Of its values, an operator that needs one
/// takes the first; only choices take several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ViewCondition {
    pub column: DeviceColumn,
    pub operator: ViewOperator,
    /// Text, a number, a date and time, or the choices.
    pub values: Vec<String>,
}

/// What a condition asks, with its value read.
#[derive(Debug, Clone, PartialEq)]
pub enum ColumnTest {
    Is(String),
    IsNot(String),
    Contains(String),
    DoesNotContain(String),
    StartsWith(String),
    Empty,
    NotEmpty,
    Equal(f64),
    NotEqual(f64),
    Less(f64),
    Greater(f64),
    Before(OffsetDateTime),
    /// At this moment or after it.
    From(OffsetDateTime),
    Within(Duration),
    Never,
    AnyOf(Vec<String>),
    NoneOf(Vec<String>),
    Yes,
    No,
}

const FIELD: &str = "conditions";

impl ViewCondition {
    /// What it asks, if its operator and value fit the column.
    pub fn test(&self) -> Result<ColumnTest, ValidationError> {
        use ViewOperator as Op;
        let wrong =
            |what: &str| ValidationError::new(FIELD, format!("{}: {what}", self.column.as_str()));
        let count = match self.operator {
            Op::IsEmpty | Op::IsNotEmpty | Op::Never | Op::Yes | Op::No => 0,
            Op::AnyOf | Op::NoneOf => self.values.len().max(1),
            _ => 1,
        };
        if self.values.len() != count {
            return Err(wrong(if count == 0 {
                "this takes no value"
            } else {
                "a value is missing"
            }));
        }
        let value = self.values.first().map_or("", |v| v.trim());
        let text = || {
            if value.is_empty() {
                Err(wrong("a value is missing"))
            } else if value.chars().count() > MAX_VALUE_CHARS || value.chars().any(char::is_control)
            {
                Err(wrong("the value is too long, or has odd characters"))
            } else {
                Ok(value.to_owned())
            }
        };
        let number = || {
            value
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| wrong("the value must be a number"))
        };
        let moment = || {
            OffsetDateTime::parse(value, &Rfc3339)
                .ok()
                // PostgreSQL has these for sure.
                .filter(|at| (1970..=9000).contains(&at.year()))
                .ok_or_else(|| wrong("the value must be a date"))
        };
        let span = |unit: i64| {
            value
                .parse::<i64>()
                .ok()
                .filter(|n| *n >= 1 && n.saturating_mul(unit) <= MAX_HOURS)
                .map(|n| Duration::hours(n * unit))
                .ok_or_else(|| wrong("the value must be a whole number, ten years at most"))
        };
        let choices = |of: &[&str]| {
            if self.values.iter().all(|v| of.contains(&v.as_str())) && self.values.len() <= of.len()
            {
                Ok(self.values.clone())
            } else {
                Err(wrong("there is no such choice"))
            }
        };
        Ok(match (self.column.kind(), self.operator) {
            (Text, Op::Is) => ColumnTest::Is(text()?),
            (Text, Op::IsNot) => ColumnTest::IsNot(text()?),
            (Text, Op::Contains) => ColumnTest::Contains(text()?),
            (Text, Op::DoesNotContain) => ColumnTest::DoesNotContain(text()?),
            (Text, Op::StartsWith) => ColumnTest::StartsWith(text()?),
            (Text, Op::IsEmpty) => ColumnTest::Empty,
            (Text, Op::IsNotEmpty) => ColumnTest::NotEmpty,
            (Number, Op::Equal) => ColumnTest::Equal(number()?),
            (Number, Op::NotEqual) => ColumnTest::NotEqual(number()?),
            (Number, Op::Less) => ColumnTest::Less(number()?),
            (Number, Op::Greater) => ColumnTest::Greater(number()?),
            (Date, Op::Before) => ColumnTest::Before(moment()?),
            (Date, Op::After) => ColumnTest::From(moment()? + Duration::DAY),
            (Date, Op::LastHours) => ColumnTest::Within(span(1)?),
            (Date, Op::LastDays) => ColumnTest::Within(span(24)?),
            (Date, Op::Never) => ColumnTest::Never,
            (Choice(of), Op::AnyOf) => ColumnTest::AnyOf(choices(of)?),
            (Choice(of), Op::NoneOf) => ColumnTest::NoneOf(choices(of)?),
            (YesNo, Op::Yes) => ColumnTest::Yes,
            (YesNo, Op::No) => ColumnTest::No,
            _ => return Err(wrong("this column has no such operator")),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn test(
        column: DeviceColumn,
        operator: ViewOperator,
        values: &[&str],
    ) -> Result<ColumnTest, ValidationError> {
        ViewCondition {
            column,
            operator,
            values: values.iter().map(|&v| v.to_owned()).collect(),
        }
        .test()
    }

    #[test]
    fn a_condition_fits_its_column() {
        use DeviceColumn as C;
        use ViewOperator as Op;
        assert_eq!(
            test(C::Name, Op::Contains, &[" web "]).unwrap(),
            ColumnTest::Contains("web".into())
        );
        assert_eq!(
            test(C::Memory, Op::Less, &["7.5"]).unwrap(),
            ColumnTest::Less(7.5)
        );
        assert_eq!(
            test(C::LastSeen, Op::LastDays, &["2"]).unwrap(),
            ColumnTest::Within(Duration::hours(48))
        );
        assert_eq!(
            test(C::LastSeen, Op::After, &["2026-03-04T00:00:00-05:00"]).unwrap(),
            ColumnTest::From(time::macros::datetime!(2026-03-05 05:00 UTC))
        );
        assert_eq!(
            test(C::Status, Op::AnyOf, &["online"]).unwrap(),
            ColumnTest::AnyOf(vec!["online".into()])
        );
        for (column, operator, values) in [
            (C::Name, Op::Less, &["1"][..]),
            (C::Name, Op::Is, &[]),
            (C::Name, Op::Is, &["  "]),
            (C::Name, Op::Is, &["a", "b"]),
            (C::Name, Op::IsEmpty, &["a"]),
            (C::Memory, Op::Equal, &["NaN"]),
            (C::Memory, Op::Equal, &["8 GB"]),
            (C::LastSeen, Op::Before, &["yesterday"]),
            (C::LastSeen, Op::LastHours, &["0"]),
            (C::LastSeen, Op::LastDays, &["9223372036854775807"]),
            (C::Status, Op::AnyOf, &[]),
            (C::Status, Op::AnyOf, &["asleep"]),
            (C::RestartPending, Op::Is, &["yes"]),
        ] {
            assert!(test(column, operator, values).is_err(), "{operator:?}");
        }
    }

    #[test]
    fn names_are_the_same_everywhere() {
        for c in DeviceColumn::ALL {
            assert_eq!(serde_json::to_value(c).unwrap(), c.as_str());
        }
    }
}
