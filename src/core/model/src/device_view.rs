// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The columns of a table of devices, and conditions on them.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{DeviceViewId, ValidationError, policy::labels};

/// Beside those that are always there.
const MAX_COLUMNS: usize = 30;
const MAX_CONDITIONS: usize = 10;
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
    DeviceType "device_type" Choice(&[
        "desktop", "server", "hypervisor", "virtual_desktop", "virtual_server", "virtual_hypervisor",
    ]),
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
    /// The name of the one it is a virtual machine on.
    Hypervisor "hypervisor" Text,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ViewDensity {
    Compact,
    Normal,
    Comfortable,
}

/// How a table of devices looks and what it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DeviceTable {
    pub name: String,
    pub description: String,
    /// Shown when a list of devices is opened and its address names no view.
    /// One view at most: saving it takes this from the one that had it.
    pub opens_first: bool,
    pub density: ViewDensity,
    /// 25, 50 or 100.
    pub rows_per_page: i32,
    pub sort: DeviceColumn,
    pub descending: bool,
    /// How often it is loaded again: 0 (never), 30, 60 or 300.
    pub refresh_seconds: i32,
    /// In order, 30 at most. Status and name are always first and not among
    /// them.
    pub columns: Vec<DeviceColumn>,
    /// All of them must hold; 10 at most.
    pub conditions: Vec<ViewCondition>,
}

impl DeviceTable {
    /// The table with its texts tidied, if it is one people can have.
    pub fn checked(mut self) -> Result<Self, ValidationError> {
        (self.name, self.description) = labels(&self.name, &self.description)?;
        if ![25, 50, 100].contains(&self.rows_per_page) {
            return Err(ValidationError::new(
                "rows_per_page",
                "must be 25, 50 or 100",
            ));
        }
        if ![0, 30, 60, 300].contains(&self.refresh_seconds) {
            return Err(ValidationError::new(
                "refresh_seconds",
                "must be 0, 30, 60 or 300",
            ));
        }
        let wrong = |what: &str| Err(ValidationError::new("columns", what));
        if self.columns.len() > MAX_COLUMNS {
            return wrong("there can be 30 at most");
        }
        for (i, c) in self.columns.iter().enumerate() {
            if matches!(c, DeviceColumn::Status | DeviceColumn::Name) {
                return wrong("status and name are always there");
            }
            if self.columns[..i].contains(c) {
                return wrong("a column can be there once");
            }
        }
        if self.conditions.len() > MAX_CONDITIONS {
            return Err(ValidationError::new(FIELD, "there can be 10 at most"));
        }
        for c in &self.conditions {
            c.test()?;
        }
        Ok(self)
    }
}

/// A view that somebody made for themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnDeviceView {
    pub id: DeviceViewId,
    /// Whether it is a tab.
    pub starred: bool,
    pub table: DeviceTable,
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
    fn a_table_has_its_limits() {
        let table = DeviceTable {
            name: " Laptops ".into(),
            description: String::new(),
            opens_first: false,
            density: ViewDensity::Normal,
            rows_per_page: 50,
            sort: DeviceColumn::Memory,
            descending: true,
            refresh_seconds: 30,
            columns: vec![DeviceColumn::Memory, DeviceColumn::Company],
            conditions: vec![],
        };
        assert_eq!(table.clone().checked().unwrap().name, "Laptops");
        let bad = ViewCondition {
            column: DeviceColumn::Name,
            operator: ViewOperator::Never,
            values: vec![],
        };
        let good = ViewCondition {
            operator: ViewOperator::IsEmpty,
            ..bad.clone()
        };
        type Change = Box<dyn Fn(&mut DeviceTable)>;
        let changes: [Change; 8] = [
            Box::new(|t| t.name = "  ".into()),
            Box::new(|t| t.rows_per_page = 1000),
            Box::new(|t| t.refresh_seconds = 1),
            Box::new(|t| t.columns.push(DeviceColumn::Memory)),
            Box::new(|t| t.columns.push(DeviceColumn::Name)),
            Box::new(|t| t.columns = DeviceColumn::ALL.to_vec()),
            Box::new(move |t| t.conditions = vec![bad.clone()]),
            Box::new(move |t| t.conditions = vec![good.clone(); 11]),
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut t = table.clone();
            change(&mut t);
            assert!(t.checked().is_err(), "{i}");
        }
    }

    #[test]
    fn names_are_the_same_everywhere() {
        for c in DeviceColumn::ALL {
            assert_eq!(serde_json::to_value(c).unwrap(), c.as_str());
        }
    }
}
