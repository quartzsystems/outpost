// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Wire representations of domain types. Domain types stay free of serde and
//! OpenAPI concerns; these are what the API sends.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// A user's role: a built-in one, or `custom` with `custom_role_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleView {
    Admin,
    Manager,
    Technician,
    ReadOnly,
    Custom,
}

impl RoleView {
    /// The role with its custom role id; the id must be given exactly for
    /// `custom`.
    pub fn with_custom(self, custom: Option<Uuid>) -> Result<model::Role, model::ValidationError> {
        let built_in = match self {
            Self::Admin => model::BuiltInRole::Admin,
            Self::Manager => model::BuiltInRole::Manager,
            Self::Technician => model::BuiltInRole::Technician,
            Self::ReadOnly => model::BuiltInRole::ReadOnly,
            Self::Custom => {
                return custom
                    .map(|id| model::Role::Custom(model::RoleId::from_uuid(id)))
                    .ok_or_else(|| {
                        model::ValidationError::new("custom_role_id", "required for a custom role")
                    });
            }
        };
        match custom {
            None => Ok(built_in.into()),
            Some(_) => Err(model::ValidationError::new(
                "custom_role_id",
                "only for a custom role",
            )),
        }
    }

    /// The built-in role, or `None` for `custom`.
    pub fn built_in(self) -> Option<model::BuiltInRole> {
        self.with_custom(None).ok().and_then(model::Role::built_in)
    }
}

impl From<model::Role> for RoleView {
    fn from(r: model::Role) -> Self {
        match r {
            model::Role::Admin => Self::Admin,
            model::Role::Manager => Self::Manager,
            model::Role::Technician => Self::Technician,
            model::Role::ReadOnly => Self::ReadOnly,
            model::Role::Custom(_) => Self::Custom,
        }
    }
}

impl From<model::BuiltInRole> for RoleView {
    fn from(r: model::BuiltInRole) -> Self {
        model::Role::from(r).into()
    }
}

/// One permission a role may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum PermissionView {
    #[serde(rename = "devices.manage")]
    DevicesManage,
    #[serde(rename = "device_groups.manage")]
    DeviceGroupsManage,
    #[serde(rename = "scripts.run")]
    ScriptsRun,
    #[serde(rename = "scripts.manage")]
    ScriptsManage,
    #[serde(rename = "terminal.connect")]
    TerminalConnect,
    #[serde(rename = "remote.connect")]
    RemoteConnect,
    #[serde(rename = "patching.manage")]
    PatchingManage,
    #[serde(rename = "policies.manage")]
    PoliciesManage,
    #[serde(rename = "alerts.manage")]
    AlertsManage,
    #[serde(rename = "companies.create")]
    CompaniesCreate,
    #[serde(rename = "companies.edit")]
    CompaniesEdit,
    #[serde(rename = "companies.archive")]
    CompaniesArchive,
    #[serde(rename = "users.manage")]
    UsersManage,
    #[serde(rename = "groups.manage")]
    GroupsManage,
    #[serde(rename = "activity_logs.view")]
    ActivityLogsView,
    #[serde(rename = "data.import")]
    DataImport,
    #[serde(rename = "data.export")]
    DataExport,
    #[serde(rename = "roles.manage")]
    RolesManage,
    #[serde(rename = "settings.manage")]
    SettingsManage,
    #[serde(rename = "administrators.manage")]
    AdministratorsManage,
}

impl From<model::Permission> for PermissionView {
    fn from(p: model::Permission) -> Self {
        use model::Permission as P;
        match p {
            P::DevicesManage => Self::DevicesManage,
            P::DeviceGroupsManage => Self::DeviceGroupsManage,
            P::ScriptsRun => Self::ScriptsRun,
            P::ScriptsManage => Self::ScriptsManage,
            P::TerminalConnect => Self::TerminalConnect,
            P::RemoteConnect => Self::RemoteConnect,
            P::PatchingManage => Self::PatchingManage,
            P::PoliciesManage => Self::PoliciesManage,
            P::AlertsManage => Self::AlertsManage,
            P::CompaniesCreate => Self::CompaniesCreate,
            P::CompaniesEdit => Self::CompaniesEdit,
            P::CompaniesArchive => Self::CompaniesArchive,
            P::UsersManage => Self::UsersManage,
            P::GroupsManage => Self::GroupsManage,
            P::ActivityLogsView => Self::ActivityLogsView,
            P::DataImport => Self::DataImport,
            P::DataExport => Self::DataExport,
            P::RolesManage => Self::RolesManage,
            P::SettingsManage => Self::SettingsManage,
            P::AdministratorsManage => Self::AdministratorsManage,
        }
    }
}

impl PermissionView {
    /// The name, as stored and sent.
    pub fn name(self) -> &'static str {
        model::Permission::ALL
            .into_iter()
            .find(|p| Self::from(*p) == self)
            .map_or("", model::Permission::as_str)
    }
}

/// The permissions of a set, in a fixed order.
pub fn permission_views(set: model::PermissionSet) -> Vec<PermissionView> {
    set.iter().map(PermissionView::from).collect()
}

/// A user account. The full name is `first_name` and `last_name` joined by a
/// space; it is derived by clients, never stored.
#[derive(Debug, Serialize, ToSchema)]
pub struct UserView {
    pub id: Uuid,
    /// A random nine-digit number, unique among users, for short addresses
    /// in the web app; the API itself takes `id`.
    pub short_id: i64,
    pub email: String,
    /// Never empty.
    pub first_name: String,
    /// May be empty.
    pub last_name: String,
    pub role: RoleView,
    /// The custom role, when `role` is `custom`.
    #[schema(required = true)]
    pub custom_role_id: Option<Uuid>,
    /// Works in every company. Administrators always do.
    pub all_companies: bool,
    /// Companies given to the user directly; groups may give more.
    pub company_ids: Vec<Uuid>,
    /// The groups the user belongs to.
    pub group_ids: Vec<Uuid>,
    /// Where to load the profile picture from, or null for the default
    /// picture. The URL changes whenever the picture does, so it can be cached.
    #[schema(required = true)]
    pub avatar_url: Option<String>,
    /// When the user last signed in; null if never.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub last_login_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Signs in with a second factor (an authenticator app).
    pub mfa_enabled: bool,
    /// An administrator requires a second factor of this user, whatever the
    /// instance setting says. Without one yet, they set it up at their next
    /// sign-in.
    pub mfa_required: bool,
}

/// The URL of a user's profile picture as of `updated_at`.
pub fn avatar_url(user: model::UserId, updated_at: OffsetDateTime) -> String {
    format!(
        "/api/v1/users/{user}/avatar?v={}",
        updated_at.unix_timestamp_nanos() / 1_000_000
    )
}

impl From<&model::User> for UserView {
    fn from(u: &model::User) -> Self {
        Self {
            id: u.id.as_uuid(),
            short_id: u.short_id,
            email: u.email.to_string(),
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            role: u.role.into(),
            custom_role_id: u.role.custom_id().map(|r| r.as_uuid()),
            all_companies: u.all_companies,
            company_ids: u.company_ids.iter().map(|o| o.as_uuid()).collect(),
            group_ids: u.group_ids.iter().map(|g| g.as_uuid()).collect(),
            avatar_url: u.avatar_updated_at.map(|at| avatar_url(u.id, at)),
            last_login_at: u.last_login_at,
            created_at: u.created_at,
            mfa_enabled: u.mfa_enabled,
            mfa_required: u.mfa_required,
        }
    }
}

/// What a new password must contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswordPolicyView {
    /// In characters, from 8 to 128.
    #[schema(minimum = 8, maximum = 128)]
    pub min_length: u16,
    /// At least one letter from A to Z.
    pub require_uppercase: bool,
    /// At least one letter from a to z.
    pub require_lowercase: bool,
    /// At least one digit.
    pub require_digit: bool,
    /// At least one character that is not a letter, digit or space.
    pub require_symbol: bool,
}

impl From<model::PasswordPolicy> for PasswordPolicyView {
    fn from(p: model::PasswordPolicy) -> Self {
        Self {
            min_length: p.min_length,
            require_uppercase: p.require_uppercase,
            require_lowercase: p.require_lowercase,
            require_digit: p.require_digit,
            require_symbol: p.require_symbol,
        }
    }
}

impl From<PasswordPolicyView> for model::PasswordPolicy {
    fn from(p: PasswordPolicyView) -> Self {
        Self {
            min_length: p.min_length,
            require_uppercase: p.require_uppercase,
            require_lowercase: p.require_lowercase,
            require_digit: p.require_digit,
            require_symbol: p.require_symbol,
        }
    }
}

/// Sign-in and password rules for every user of the instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SecuritySettings {
    /// Every user must sign in with a second factor. Users without one are
    /// asked to set it up and can do nothing else until they have.
    pub require_mfa: bool,
    /// Applies to passwords set from now on.
    pub password_policy: PasswordPolicyView,
    /// A session unused for this many minutes ends (5 to 720; 30 if left
    /// out). Sessions end after 12 hours regardless.
    #[serde(default = "default_idle_timeout")]
    #[schema(default = 30, minimum = 5, maximum = 720)]
    pub idle_timeout_minutes: u16,
}

fn default_idle_timeout() -> u16 {
    model::DEFAULT_IDLE_TIMEOUT_MINUTES
}

impl From<model::SecuritySettings> for SecuritySettings {
    fn from(s: model::SecuritySettings) -> Self {
        Self {
            require_mfa: s.require_mfa,
            password_policy: s.password_policy.into(),
            idle_timeout_minutes: s.idle_timeout_minutes,
        }
    }
}

impl From<SecuritySettings> for model::SecuritySettings {
    fn from(s: SecuritySettings) -> Self {
        Self {
            require_mfa: s.require_mfa,
            password_policy: s.password_policy.into(),
            idle_timeout_minutes: s.idle_timeout_minutes,
        }
    }
}
