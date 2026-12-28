// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Roles, permissions and company access.
//!
//! A user has one role: a built-in one, whose permissions are fixed here, or a
//! custom one, whose permissions an administrator picks from [`Permission`]
//! (all but the administrator-only ones). Company access says which
//! companies the user works in: all of them, or the ones given to the user
//! and to the user's groups. Administrators always have every permission and
//! every company.

use std::{collections::BTreeSet, fmt, str::FromStr};

use time::OffsetDateTime;

use crate::{CompanyId, GroupId, RoleId, User, UserId, ValidationError};

/// One thing a role may allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    /// Add, edit and remove devices and enrollment tokens.
    DevicesManage,
    /// Create, edit and delete groups of devices.
    DeviceGroupsManage,
    /// Run tasks on devices and schedule them.
    ScriptsRun,
    /// Create, edit and delete tasks; needs access to all companies.
    ScriptsManage,
    /// Open a terminal on devices.
    TerminalConnect,
    /// Start remote desktop sessions.
    RemoteConnect,
    /// Approve and schedule updates.
    PatchingManage,
    /// Create policies and assign them.
    PoliciesManage,
    /// Acknowledge and close alerts.
    AlertsManage,
    /// Create companies; needs access to all companies.
    CompaniesCreate,
    /// Rename the companies the user can access.
    CompaniesEdit,
    /// Archive the companies the user can access.
    CompaniesArchive,
    /// Add, edit and delete users other than administrators.
    UsersManage,
    /// Edit the groups the user belongs to, and create groups.
    GroupsManage,
    /// See the activity logs.
    ActivityLogsView,
    /// Import data; needs access to all companies.
    DataImport,
    /// Export all data. Administrators only.
    DataExport,
    /// Create, edit and delete custom roles. Administrators only.
    RolesManage,
    /// Change instance settings. Administrators only.
    SettingsManage,
    /// Add, edit and delete administrators. Administrators only.
    AdministratorsManage,
}

impl Permission {
    pub const ALL: [Self; 20] = [
        Self::DevicesManage,
        Self::DeviceGroupsManage,
        Self::ScriptsRun,
        Self::ScriptsManage,
        Self::TerminalConnect,
        Self::RemoteConnect,
        Self::PatchingManage,
        Self::PoliciesManage,
        Self::AlertsManage,
        Self::CompaniesCreate,
        Self::CompaniesEdit,
        Self::CompaniesArchive,
        Self::UsersManage,
        Self::GroupsManage,
        Self::ActivityLogsView,
        Self::DataImport,
        Self::DataExport,
        Self::RolesManage,
        Self::SettingsManage,
        Self::AdministratorsManage,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DevicesManage => "devices.manage",
            Self::DeviceGroupsManage => "device_groups.manage",
            Self::ScriptsRun => "scripts.run",
            Self::ScriptsManage => "scripts.manage",
            Self::TerminalConnect => "terminal.connect",
            Self::RemoteConnect => "remote.connect",
            Self::PatchingManage => "patching.manage",
            Self::PoliciesManage => "policies.manage",
            Self::AlertsManage => "alerts.manage",
            Self::CompaniesCreate => "companies.create",
            Self::CompaniesEdit => "companies.edit",
            Self::CompaniesArchive => "companies.archive",
            Self::UsersManage => "users.manage",
            Self::GroupsManage => "groups.manage",
            Self::ActivityLogsView => "activity_logs.view",
            Self::DataImport => "data.import",
            Self::DataExport => "data.export",
            Self::RolesManage => "roles.manage",
            Self::SettingsManage => "settings.manage",
            Self::AdministratorsManage => "administrators.manage",
        }
    }

    /// Only administrators have it; a custom role cannot.
    pub const fn is_administrator_only(self) -> bool {
        matches!(
            self,
            Self::DataExport
                | Self::RolesManage
                | Self::SettingsManage
                | Self::AdministratorsManage
        )
    }

    /// Opens part of Admin.
    pub const fn is_administration(self) -> bool {
        matches!(
            self,
            Self::UsersManage
                | Self::GroupsManage
                | Self::ActivityLogsView
                | Self::DataImport
                | Self::DataExport
                | Self::RolesManage
                | Self::SettingsManage
                | Self::AdministratorsManage
        )
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Permission {
    type Err = ValidationError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str() == s)
            .ok_or_else(|| ValidationError::new("permissions", format!("unknown permission '{s}'")))
    }
}

/// A set of permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PermissionSet(u32);

impl PermissionSet {
    pub const EMPTY: Self = Self(0);

    pub const fn of(permissions: &[Permission]) -> Self {
        let mut bits = 0;
        let mut i = 0;
        while i < permissions.len() {
            bits |= permissions[i].bit();
            i += 1;
        }
        Self(bits)
    }

    pub fn all() -> Self {
        Self::of(&Permission::ALL)
    }

    pub const fn contains(self, p: Permission) -> bool {
        self.0 & p.bit() != 0
    }

    pub fn insert(&mut self, p: Permission) {
        self.0 |= p.bit();
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Every permission in `self` is in `other`.
    pub const fn is_subset_of(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// In the order of [`Permission::ALL`].
    pub fn iter(self) -> impl Iterator<Item = Permission> {
        Permission::ALL
            .into_iter()
            .filter(move |p| self.contains(*p))
    }

    /// Parses stored or submitted permission names.
    pub fn parse<S: AsRef<str>>(names: &[S]) -> Result<Self, ValidationError> {
        names
            .iter()
            .map(|n| n.as_ref().parse::<Permission>())
            .collect()
    }

    pub fn names(self) -> Vec<String> {
        self.iter().map(|p| p.as_str().to_owned()).collect()
    }
}

impl FromIterator<Permission> for PermissionSet {
    fn from_iter<I: IntoIterator<Item = Permission>>(iter: I) -> Self {
        let mut set = Self::EMPTY;
        for p in iter {
            set.insert(p);
        }
        set
    }
}

/// The roles every instance has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInRole {
    Admin,
    Manager,
    Technician,
    ReadOnly,
}

impl BuiltInRole {
    pub const ALL: [Self; 4] = [Self::Admin, Self::Manager, Self::Technician, Self::ReadOnly];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Manager => "manager",
            Self::Technician => "technician",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn permissions(self) -> PermissionSet {
        use Permission::*;
        match self {
            Self::Admin => PermissionSet::all(),
            Self::Manager => PermissionSet::of(&[
                DevicesManage,
                DeviceGroupsManage,
                ScriptsRun,
                ScriptsManage,
                TerminalConnect,
                RemoteConnect,
                PatchingManage,
                PoliciesManage,
                AlertsManage,
                CompaniesCreate,
                CompaniesEdit,
                CompaniesArchive,
                UsersManage,
                GroupsManage,
                ActivityLogsView,
                DataImport,
            ]),
            Self::Technician => PermissionSet::of(&[
                DevicesManage,
                DeviceGroupsManage,
                ScriptsRun,
                TerminalConnect,
                RemoteConnect,
                PatchingManage,
                AlertsManage,
            ]),
            Self::ReadOnly => PermissionSet::EMPTY,
        }
    }
}

impl FromStr for BuiltInRole {
    type Err = ValidationError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| ValidationError::new("role", format!("unknown role '{s}'")))
    }
}

/// A user's role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Admin,
    Manager,
    Technician,
    ReadOnly,
    Custom(RoleId),
}

impl Role {
    /// Stored in `users.role`; a custom role also sets `users.custom_role_id`.
    pub const fn as_str(self) -> &'static str {
        match self.built_in() {
            Some(r) => r.as_str(),
            None => "custom",
        }
    }

    pub const fn built_in(self) -> Option<BuiltInRole> {
        match self {
            Self::Admin => Some(BuiltInRole::Admin),
            Self::Manager => Some(BuiltInRole::Manager),
            Self::Technician => Some(BuiltInRole::Technician),
            Self::ReadOnly => Some(BuiltInRole::ReadOnly),
            Self::Custom(_) => None,
        }
    }

    pub const fn custom_id(self) -> Option<RoleId> {
        match self {
            Self::Custom(id) => Some(id),
            _ => None,
        }
    }

    /// The role stored as `role` and `custom_role_id`.
    pub fn from_parts(role: &str, custom: Option<RoleId>) -> Result<Self, ValidationError> {
        match (role, custom) {
            ("custom", Some(id)) => Ok(Self::Custom(id)),
            ("custom", None) => Err(ValidationError::new("role", "custom role without an id")),
            (other, None) => Ok(other.parse::<BuiltInRole>()?.into()),
            (_, Some(_)) => Err(ValidationError::new(
                "role",
                "only a custom role has a custom role id",
            )),
        }
    }

    pub const fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }

    /// The role's permissions; `custom` is the custom role's, ignored otherwise.
    pub fn permissions(self, custom: PermissionSet) -> PermissionSet {
        match self.built_in() {
            Some(r) => r.permissions(),
            None => custom,
        }
    }
}

impl From<BuiltInRole> for Role {
    fn from(r: BuiltInRole) -> Self {
        match r {
            BuiltInRole::Admin => Self::Admin,
            BuiltInRole::Manager => Self::Manager,
            BuiltInRole::Technician => Self::Technician,
            BuiltInRole::ReadOnly => Self::ReadOnly,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which companies someone works in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanyAccess {
    All,
    Only(BTreeSet<CompanyId>),
}

impl CompanyAccess {
    pub fn allows(&self, company: CompanyId) -> bool {
        match self {
            Self::All => true,
            Self::Only(companies) => companies.contains(&company),
        }
    }

    pub const fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// What a signed-in user may do: computed from the role, the custom role's
/// permissions and the user's and groups' companies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub permissions: PermissionSet,
    pub companies: CompanyAccess,
    /// The groups the user belongs to.
    pub groups: BTreeSet<GroupId>,
}

impl Access {
    /// `custom` is the custom role's permissions (ignored for built-in
    /// roles); `group_companies` the companies of the user's groups.
    pub fn for_user(
        user: &User,
        custom: PermissionSet,
        group_companies: impl IntoIterator<Item = CompanyId>,
    ) -> Self {
        let companies = if user.role.is_admin() || user.all_companies {
            CompanyAccess::All
        } else {
            CompanyAccess::Only(
                user.company_ids
                    .iter()
                    .copied()
                    .chain(group_companies)
                    .collect(),
            )
        };
        Self {
            permissions: user.role.permissions(custom),
            companies,
            groups: user.group_ids.iter().copied().collect(),
        }
    }

    pub fn can(&self, p: Permission) -> bool {
        self.permissions.contains(p)
    }
}

/// Longest role or group name, in characters.
pub const MAX_LABEL_CHARS: usize = 100;
/// Longest role or group description, in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 500;

fn label(field: &'static str, value: &str) -> Result<String, ValidationError> {
    let v = value.trim();
    if v.is_empty() || v.chars().count() > MAX_LABEL_CHARS {
        return Err(ValidationError::new(
            field,
            format!("must be 1 to {MAX_LABEL_CHARS} characters"),
        ));
    }
    Ok(v.to_owned())
}

fn description_text(value: &str) -> Result<String, ValidationError> {
    let v = value.trim();
    if v.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(ValidationError::new(
            "description",
            format!("must be at most {MAX_DESCRIPTION_CHARS} characters"),
        ));
    }
    Ok(v.to_owned())
}

/// A role an administrator defined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomRole {
    pub id: RoleId,
    pub short_id: i64,
    pub name: String,
    pub description: String,
    pub permissions: PermissionSet,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// A custom role's name, description and permissions; validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleInput {
    pub name: String,
    pub description: String,
    pub permissions: PermissionSet,
}

impl RoleInput {
    pub fn new<S: AsRef<str>>(
        name: &str,
        description: &str,
        permissions: &[S],
    ) -> Result<Self, ValidationError> {
        let permissions = PermissionSet::parse(permissions)?;
        if let Some(p) = permissions.iter().find(|p| p.is_administrator_only()) {
            return Err(ValidationError::new(
                "permissions",
                format!("'{p}' is for administrators only"),
            ));
        }
        Ok(Self {
            name: label("name", name)?,
            description: description_text(description)?,
            permissions,
        })
    }
}

/// A group of users, and the companies its members can access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    pub short_id: i64,
    pub name: String,
    pub description: String,
    /// New companies are added to the group as they are created.
    pub auto_add_companies: bool,
    /// Active members only.
    pub member_ids: Vec<UserId>,
    pub company_ids: Vec<CompanyId>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// A group's fields; validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInput {
    pub name: String,
    pub description: String,
    pub auto_add_companies: bool,
    pub member_ids: BTreeSet<UserId>,
    pub company_ids: BTreeSet<CompanyId>,
}

impl GroupInput {
    pub fn new(
        name: &str,
        description: &str,
        auto_add_companies: bool,
        member_ids: impl IntoIterator<Item = UserId>,
        company_ids: impl IntoIterator<Item = CompanyId>,
    ) -> Result<Self, ValidationError> {
        Ok(Self {
            name: label("name", name)?,
            description: description_text(description)?,
            auto_add_companies,
            member_ids: member_ids.into_iter().collect(),
            company_ids: company_ids.into_iter().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsets() {
        use Permission::*;
        let users = PermissionSet::of(&[UsersManage]);
        let both = PermissionSet::of(&[UsersManage, GroupsManage]);
        assert!(users.is_subset_of(both));
        assert!(!both.is_subset_of(users));
        assert!(PermissionSet::EMPTY.is_subset_of(users));
        assert!(both.is_subset_of(PermissionSet::all()));
    }

    #[test]
    fn permission_names_round_trip() {
        for p in Permission::ALL {
            assert_eq!(p.as_str().parse::<Permission>().unwrap(), p);
        }
        assert!("everything".parse::<Permission>().is_err());
        let set = PermissionSet::parse(&["users.manage", "data.import"]).unwrap();
        assert_eq!(set.names(), ["users.manage", "data.import"]);
    }

    #[test]
    fn built_in_roles_are_nested() {
        let order = [
            BuiltInRole::ReadOnly,
            BuiltInRole::Technician,
            BuiltInRole::Manager,
            BuiltInRole::Admin,
        ];
        for pair in order.windows(2) {
            let (lower, higher) = (pair[0].permissions(), pair[1].permissions());
            assert!(lower.iter().all(|p| higher.contains(p)), "{pair:?}");
            assert!(higher.len() > lower.len(), "{pair:?}");
        }
        // Only administrators have the administrator-only permissions.
        for r in BuiltInRole::ALL {
            let has = r
                .permissions()
                .iter()
                .any(Permission::is_administrator_only);
            assert_eq!(has, r == BuiltInRole::Admin, "{r:?}");
        }
        // Managers have everything else.
        for p in Permission::ALL {
            assert_eq!(
                BuiltInRole::Manager.permissions().contains(p),
                !p.is_administrator_only(),
                "{p}"
            );
        }
        assert_eq!(
            BuiltInRole::Technician.permissions().names(),
            [
                "devices.manage",
                "device_groups.manage",
                "scripts.run",
                "terminal.connect",
                "remote.connect",
                "patching.manage",
                "alerts.manage"
            ]
        );
    }

    #[test]
    fn roles_are_stored_as_two_parts() {
        let id = RoleId::new();
        assert_eq!(
            Role::from_parts("custom", Some(id)).unwrap(),
            Role::Custom(id)
        );
        assert_eq!(Role::from_parts("read_only", None).unwrap(), Role::ReadOnly);
        assert!(Role::from_parts("custom", None).is_err());
        assert!(Role::from_parts("admin", Some(id)).is_err());
        assert!(Role::from_parts("member", None).is_err());
        assert_eq!(Role::Custom(id).as_str(), "custom");
        let custom = PermissionSet::of(&[Permission::UsersManage]);
        assert_eq!(Role::Custom(id).permissions(custom), custom);
        assert_eq!(Role::ReadOnly.permissions(custom), PermissionSet::EMPTY);
    }

    #[test]
    fn custom_roles_cannot_have_administrator_permissions() {
        assert!(RoleInput::new("Help desk", "", &["users.manage"]).is_ok());
        let err = RoleInput::new("Help desk", "", &["roles.manage"]).unwrap_err();
        assert_eq!(err.field, "permissions");
        assert!(RoleInput::new(" ", "", &[] as &[&str]).is_err());
        assert!(RoleInput::new("x", "", &["nope"]).is_err());
    }

    #[test]
    fn company_access() {
        let a = CompanyId::new();
        let b = CompanyId::new();
        assert!(CompanyAccess::All.allows(a));
        let only = CompanyAccess::Only([a].into());
        assert!(only.allows(a));
        assert!(!only.allows(b));
    }
}
