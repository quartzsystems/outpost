// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Domain types, identifiers and validation. No I/O.

mod access;
mod avatar;
mod communicator;
mod company;
mod device;
mod device_group;
mod device_view;
mod error;
mod exclusion;
mod guest;
mod id;
mod instance;
mod policy;
mod remote_desktop;
mod settings;
mod task;
mod user;

pub use access::{
    Access, BuiltInRole, CompanyAccess, CustomRole, Group, GroupInput, MAX_DESCRIPTION_CHARS,
    MAX_LABEL_CHARS, Permission, PermissionSet, Role, RoleInput,
};
pub use avatar::{Avatar, ImageFormat, MAX_AVATAR_BYTES};
pub use communicator::{
    AskPermission, CommunicatorSettings, MAX_LINKS, MAX_TRAY_NAME_CHARS, SessionSettings, TrayLink,
    TraySettings, Unanswered, WAIT_RANGE,
};
pub use company::{
    Address, AddressInput, Company, CompanyPatch, MAX_COMPANY_DESCRIPTION_CHARS, NewCompany, Site,
};
pub use device::{
    AgentKind, AgentSeen, DEFAULT_TOKEN_DAYS, Device, DeviceFacts, DevicePatching, DeviceType,
    DeviceUninstall, EnrollmentToken, MAX_FRIENDLY_NAME_CHARS, MAX_TOKEN_DAYS, NewEnrollmentToken,
    OsFamily, friendly_name,
};
pub use device_group::{
    AgentVersionOp, AmountOp, Condition, ConditionGroup, DeviceGroup, DeviceGroupInput, GroupScope,
    HasOp, IsOp, MAX_CONDITIONS, Match, NameOp, RULES_FORMAT, Rules, SeenOp, SoftwareVersion,
    TextOp, VersionOp, VersionTextOp,
};
pub use device_view::{
    ColumnKind, ColumnTest, DeviceColumn, DeviceTable, OwnDeviceView, ViewCondition, ViewDensity,
    ViewOperator,
};
pub use error::ValidationError;
pub use exclusion::{Exclusion, ExclusionInput, ExclusionTarget, ExclusionTargetInput};
pub use guest::{Guest, GuestKind, GuestState, LinkedDevice, mac_address, uuid_key};
pub use id::{
    AlertId, AuditId, CheckId, CompanyId, DeviceGroupId, DeviceId, DeviceViewId, EnrollmentTokenId,
    ExclusionId, GroupId, InstallId, JobId, PackageId, PolicyId, RemoteSessionId, RoleId, RunId,
    ScheduledTaskId, SessionId, SiteId, TaskId, TaskVersionId, TerminalSessionId, UninstallId,
    UpdateId, UserId,
};
pub use instance::{
    BrandingSettings, CornerRadius, DEFAULT_SMTP_PORT, EmailSettings, MAX_SITE_URL_CHARS, SmtpAuth,
    SmtpSecurity,
};
pub use policy::{
    AlertSettings, Check, CheckKind, CheckedDevices, DevicePolicy, FreeSpace, HISTORY_DAYS_RANGE,
    MAX_CHECKS, Named, Package, PackageInput, Policy, PolicyContent, PolicyFeatures, PolicyInput,
    PolicyKind, PolicySettings, Severity, TaskSettings, Volumes, check_id,
};
pub use remote_desktop::{RemoteDesktop, RemoteDesktopState, RemotePermission};
pub use settings::{
    DEFAULT_IDLE_TIMEOUT_MINUTES, DEFAULT_PASSWORD_LENGTH, IDLE_TIMEOUT_MINUTES_RANGE,
    MAX_PASSWORD_LENGTH, MIN_PASSWORD_LENGTH, PasswordPolicy, SecuritySettings,
};
pub use task::{
    DEFAULT_TASK_TIMEOUT, MAX_TASK_DESCRIPTION_CHARS, MAX_TASK_NAME_CHARS, RunCounts, RunRef,
    RunStatus, Target, TaskContent, TaskInput, TaskKind, TaskVersion, system_of, task_name,
};
pub use time::OffsetDateTime;
pub use user::{Email, MAX_NAME_CHARS, NewUser, PersonName, User};
