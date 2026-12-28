// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Groups of devices: what they may hold, and the rules of dynamic ones.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    CompanyId, DeviceGroupId, DeviceType, MAX_DESCRIPTION_CHARS, OsFamily, SiteId, UserId,
    ValidationError,
};

/// The format of [`Rules`] this version reads and writes.
pub const RULES_FORMAT: u32 = 1;
/// Conditions in one set of rules, those of its nested groups included.
pub const MAX_CONDITIONS: usize = 50;
const MAX_GROUP_NAME_CHARS: usize = 100;
const MAX_VALUE_CHARS: usize = 200;
/// Ten years.
const MAX_DAYS: u32 = 3650;
/// In GB: 1 PB.
const MAX_MEMORY: u32 = 1 << 20;

/// Which devices a group can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupScope {
    All,
    Company(CompanyId),
    Site(SiteId),
}

/// Whether all conditions have to hold, or any one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupMatch))]
#[serde(rename_all = "snake_case")]
pub enum Match {
    All,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupIsOp))]
#[serde(rename_all = "snake_case")]
pub enum IsOp {
    Is,
    IsNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupTextOp))]
#[serde(rename_all = "snake_case")]
pub enum TextOp {
    Is,
    IsNot,
    Contains,
    DoesNotContain,
    StartsWith,
    EndsWith,
}

/// For names of systems, which end in a version, and versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupVersionTextOp))]
#[serde(rename_all = "snake_case")]
pub enum VersionTextOp {
    Is,
    Contains,
    AtLeast,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupNameOp))]
#[serde(rename_all = "snake_case")]
pub enum NameOp {
    Is,
    Contains,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupVersionOp))]
#[serde(rename_all = "snake_case")]
pub enum VersionOp {
    Is,
    AtLeast,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupAgentVersionOp))]
#[serde(rename_all = "snake_case")]
pub enum AgentVersionOp {
    Is,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupAmountOp))]
#[serde(rename_all = "snake_case")]
pub enum AmountOp {
    AtLeast,
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupSeenOp))]
#[serde(rename_all = "snake_case")]
pub enum SeenOp {
    Within,
    NotWithin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupHasOp))]
#[serde(rename_all = "snake_case")]
pub enum HasOp {
    Has,
    DoesNotHave,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupSoftwareVersion))]
#[serde(deny_unknown_fields)]
pub struct SoftwareVersion {
    pub op: VersionOp,
    pub value: String,
}

/// One thing to look at, and what it has to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupCondition))]
#[serde(tag = "field", rename_all = "snake_case", deny_unknown_fields)]
pub enum Condition {
    Company {
        op: IsOp,
        id: Uuid,
    },
    Site {
        op: IsOp,
        id: Uuid,
    },
    Name {
        op: TextOp,
        value: String,
    },
    FriendlyName {
        op: TextOp,
        value: String,
    },
    LastUser {
        op: TextOp,
        value: String,
    },
    OperatingSystem {
        op: IsOp,
        value: OsFamily,
    },
    OsName {
        op: VersionTextOp,
        value: String,
    },
    OsVersion {
        op: VersionTextOp,
        value: String,
    },
    DeviceType {
        value: DeviceType,
    },
    Virtual {
        value: bool,
    },
    Architecture {
        value: String,
    },
    Manufacturer {
        op: NameOp,
        value: String,
    },
    Model {
        op: NameOp,
        value: String,
    },
    /// In GB.
    Memory {
        op: AmountOp,
        value: u32,
    },
    Software {
        op: HasOp,
        name_op: NameOp,
        name: String,
        #[cfg_attr(feature = "openapi", schema(required = true))]
        version: Option<SoftwareVersion>,
    },
    AgentVersion {
        op: AgentVersionOp,
        value: String,
    },
    RestartPending {
        value: bool,
    },
    LastSeen {
        op: SeenOp,
        days: u32,
    },
    /// In percent.
    UpdateCompliance {
        op: AmountOp,
        value: u32,
    },
    UpdatePolicy {
        op: IsOp,
        id: Uuid,
    },
    Package {
        op: IsOp,
        id: Uuid,
    },
    Group {
        op: IsOp,
        id: Uuid,
    },
}

/// Conditions inside rules, for "A and (B or C)".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupConditionGroup))]
#[serde(deny_unknown_fields)]
pub struct ConditionGroup {
    #[serde(rename = "match")]
    pub matching: Match,
    pub conditions: Vec<Condition>,
}

/// Which devices a dynamic group holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = GroupRules))]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub format: u32,
    #[serde(rename = "match")]
    pub matching: Match,
    pub conditions: Vec<Condition>,
    pub groups: Vec<ConditionGroup>,
}

fn wrong(message: impl Into<String>) -> ValidationError {
    ValidationError::new("rules", message)
}

fn text(value: &mut String) -> Result<(), ValidationError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_VALUE_CHARS
        || trimmed.contains(char::is_control)
    {
        return Err(wrong(format!(
            "every condition needs a value of 1 to {MAX_VALUE_CHARS} characters"
        )));
    }
    *value = trimmed.to_owned();
    Ok(())
}

fn version(value: &mut String) -> Result<(), ValidationError> {
    text(value)?;
    if value.contains(|c: char| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err(wrong("a version to compare with needs a number in it"))
    }
}

impl Condition {
    fn check(&mut self) -> Result<(), ValidationError> {
        match self {
            Self::Company { .. }
            | Self::Site { .. }
            | Self::OperatingSystem { .. }
            | Self::DeviceType { .. }
            | Self::Virtual { .. }
            | Self::RestartPending { .. }
            | Self::UpdatePolicy { .. }
            | Self::Package { .. }
            | Self::Group { .. } => Ok(()),
            Self::Name { value, .. }
            | Self::FriendlyName { value, .. }
            | Self::LastUser { value, .. }
            | Self::Architecture { value }
            | Self::Manufacturer { value, .. }
            | Self::Model { value, .. } => text(value),
            Self::OsName { op, value } | Self::OsVersion { op, value } => match op {
                VersionTextOp::Is | VersionTextOp::Contains => text(value),
                VersionTextOp::AtLeast | VersionTextOp::Below => version(value),
            },
            Self::AgentVersion { value, .. } => version(value),
            Self::Memory { value, .. } => (1..=MAX_MEMORY)
                .contains(value)
                .then_some(())
                .ok_or_else(|| wrong(format!("memory must be 1 to {MAX_MEMORY} GB"))),
            Self::Software {
                op, name, version, ..
            } => {
                text(name)?;
                match version {
                    None => Ok(()),
                    Some(_) if *op == HasOp::DoesNotHave => Err(wrong(
                        "software a device does not have cannot have a version",
                    )),
                    Some(v) => self::version(&mut v.value),
                }
            }
            Self::LastSeen { days, .. } => (1..=MAX_DAYS)
                .contains(days)
                .then_some(())
                .ok_or_else(|| wrong(format!("last seen must be 1 to {MAX_DAYS} days"))),
            Self::UpdateCompliance { value, .. } => (1..=100)
                .contains(value)
                .then_some(())
                .ok_or_else(|| wrong("update compliance must be 1 to 100 percent")),
        }
    }
}

impl Rules {
    /// Checks the rules and trims what was typed into them.
    pub fn check(mut self) -> Result<Self, ValidationError> {
        if self.format != RULES_FORMAT {
            return Err(wrong(format!("format must be {RULES_FORMAT}")));
        }
        if self.conditions.is_empty() && self.groups.is_empty() {
            return Err(wrong("at least one condition is needed"));
        }
        if self.groups.iter().any(|g| g.conditions.is_empty()) {
            return Err(wrong("a condition group needs at least one condition"));
        }
        if self.conditions().count() > MAX_CONDITIONS {
            return Err(wrong(format!("at most {MAX_CONDITIONS} conditions")));
        }
        let nested = self.groups.iter_mut().flat_map(|g| &mut g.conditions);
        for condition in self.conditions.iter_mut().chain(nested) {
            condition.check()?;
        }
        Ok(self)
    }

    /// Every condition, those of nested groups included.
    pub fn conditions(&self) -> impl Iterator<Item = &Condition> {
        self.conditions
            .iter()
            .chain(self.groups.iter().flat_map(|g| &g.conditions))
    }

    /// The groups these rules name.
    pub fn group_ids(&self) -> impl Iterator<Item = DeviceGroupId> {
        self.conditions().filter_map(|c| match c {
            Condition::Group { id, .. } => Some(DeviceGroupId::from_uuid(*id)),
            _ => None,
        })
    }

    /// Whether they look at how up to date a device is, which exclusions
    /// change.
    pub fn look_at_compliance(&self) -> bool {
        self.conditions()
            .any(|c| matches!(c, Condition::UpdateCompliance { .. }))
    }
}

/// What a person decides about a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceGroupInput {
    pub name: String,
    pub description: String,
    pub scope: GroupScope,
    /// `None` for a static group.
    pub rules: Option<Rules>,
}

impl DeviceGroupInput {
    pub fn new(
        name: &str,
        description: &str,
        scope: GroupScope,
        rules: Option<Rules>,
    ) -> Result<Self, ValidationError> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_GROUP_NAME_CHARS
            || name.contains(char::is_control)
        {
            return Err(ValidationError::new(
                "name",
                format!("must be 1 to {MAX_GROUP_NAME_CHARS} characters"),
            ));
        }
        let description = description.trim();
        if description.chars().count() > MAX_DESCRIPTION_CHARS || description.contains('\0') {
            return Err(ValidationError::new(
                "description",
                format!("must be at most {MAX_DESCRIPTION_CHARS} characters"),
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            description: description.to_owned(),
            scope,
            rules: rules.map(Rules::check).transpose()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceGroup {
    pub id: DeviceGroupId,
    pub short_id: i64,
    pub name: String,
    pub description: String,
    pub scope: GroupScope,
    /// The company of the scope, also for a site.
    pub company_id: Option<CompanyId>,
    pub company_name: Option<String>,
    pub site_name: Option<String>,
    /// `None` for a static group.
    pub rules: Option<Rules>,
    pub created_by: UserId,
    pub created_by_name: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::{Value, json};

    use super::*;

    fn rules(conditions: Value, groups: Value) -> Result<Rules, String> {
        serde_json::from_value::<Rules>(
            json!({ "format": 1, "match": "all", "conditions": conditions, "groups": groups }),
        )
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| e.to_string())
    }

    #[test]
    fn rules_are_checked_and_trimmed() {
        let firefox = json!({ "field": "software", "op": "has", "name_op": "contains",
                              "name": " Firefox ", "version": null });
        let checked = rules(json!([firefox]), json!([])).unwrap();
        assert!(matches!(
            &checked.conditions[0],
            Condition::Software { name, .. } if name == "Firefox"
        ));
        let nested = json!([{ "match": "any", "conditions": [firefox] }]);
        assert_eq!(rules(json!([]), nested).unwrap().conditions().count(), 1);

        for (conditions, groups) in [
            (json!([]), json!([])),
            (
                json!([firefox]),
                json!([{ "match": "any", "conditions": [] }]),
            ),
            (
                json!([{ "field": "name", "op": "is", "value": " " }]),
                json!([]),
            ),
            (
                json!([{ "field": "name", "op": "within", "value": "a" }]),
                json!([]),
            ),
            (json!([{ "field": "online", "value": true }]), json!([])),
            (
                json!([{ "field": "virtual", "value": true, "more": 1 }]),
                json!([]),
            ),
            (
                json!([{ "field": "memory", "op": "below", "value": 0 }]),
                json!([]),
            ),
            (
                json!([{ "field": "last_seen", "op": "within", "days": 0 }]),
                json!([]),
            ),
            (
                json!([{ "field": "update_compliance", "op": "below", "value": 101 }]),
                json!([]),
            ),
            (
                json!([{ "field": "agent_version", "op": "below", "value": "new" }]),
                json!([]),
            ),
            (
                json!([{ "field": "software", "op": "does_not_have", "name_op": "is", "name": "a",
                      "version": { "op": "is", "value": "1" } }]),
                json!([]),
            ),
            (json!(vec![firefox.clone(); MAX_CONDITIONS + 1]), json!([])),
        ] {
            assert!(rules(conditions.clone(), groups).is_err(), "{conditions}");
        }
        let mut old = checked;
        old.format = 0;
        assert!(old.check().is_err());
    }

    #[test]
    fn names_are_needed() {
        let new = |name: &str| DeviceGroupInput::new(name, " x ", GroupScope::All, None);
        assert_eq!(new(" Laptops ").unwrap().name, "Laptops");
        assert_eq!(new("Laptops").unwrap().description, "x");
        assert!(new(" ").is_err());
        assert!(new(&"a".repeat(101)).is_err());
    }
}
