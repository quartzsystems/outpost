// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Authorization: the single decision point.
//!
//! Every handler calls [`authorize`] before acting; handlers never inspect roles
//! or permissions themselves. The decision uses the actor's [`Access`]: the
//! permissions of their role and the companies they can access, directly
//! or through their groups. Administrators may do everything.

use model::{Access, CompanyId, GroupId, Permission, PermissionSet, Role, RoleId, UserId};

/// Who is acting.
#[derive(Debug, Clone, Copy)]
pub struct Actor<'a> {
    pub user_id: UserId,
    pub role: Role,
    pub access: &'a Access,
}

impl Actor<'_> {
    fn can(&self, p: Permission) -> bool {
        self.access.can(p)
    }

    fn in_company(&self, company: CompanyId) -> bool {
        self.access.companies.allows(company)
    }
}

/// What the actor wants to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Use some part of Admin.
    AdminAccess,
    /// Read one's own session and profile.
    SessionRead,
    /// End one's own session.
    SessionEnd,
    /// List user accounts: to manage users or groups.
    UserList,
    /// Create a user account.
    UserCreate,
    /// Change a user's e-mail address, name, role, companies or groups.
    UserUpdate,
    /// Delete (archive) a user account.
    UserDelete,
    /// Make someone an administrator, or change or delete an administrator.
    /// Checked in addition to the user action.
    AdministratorManage,
    /// Give a user a role with these permissions, or act on a user who has
    /// them (update, delete, reset their second factor or password): only
    /// with every one of them oneself. Checked in addition to the user action,
    /// against [`Resource::Permissions`].
    RoleAssign,
    /// See a user's profile picture. Everyone signed in sees everyone's.
    UserAvatarRead,
    /// Set or remove a user's profile picture: one's own only.
    UserAvatarUpdate,
    /// List roles: to manage roles or to give users one.
    RoleList,
    RoleCreate,
    RoleUpdate,
    RoleDelete,
    /// List groups: to manage groups or to put users in them.
    GroupList,
    GroupCreate,
    /// Change a group, its members or its companies.
    GroupUpdate,
    GroupDelete,
    /// Give a user or group access to a company (on top of the user or
    /// group action): only to one the actor can access.
    CompanyGrant,
    /// Give a user access to all companies, or let a group take new ones
    /// automatically: only an actor who has all.
    CompanyGrantAll,
    /// List the companies one can access.
    CompanyList,
    CompanyCreate,
    CompanyRead,
    CompanyUpdate,
    CompanyArchive,
    /// Add a company type or status, for everyone to pick from.
    CompanyLabelCreate,
    /// Rename or archive a company type or status: an instance setting.
    CompanyLabelManage,
    /// Add a company to, or take it from, one's own favorites.
    CompanyFavorite,
    /// List the devices of the companies one can access.
    DeviceList,
    /// See a device of the company.
    DeviceRead,
    /// Change a device's friendly name, or move it to another site.
    DeviceUpdate,
    /// Archive a device: its agents are refused from then on.
    DeviceArchive,
    /// List the enrollment tokens of the companies one can access.
    EnrollmentTokenList,
    /// Create an enrollment token for a site of the company.
    EnrollmentTokenCreate,
    EnrollmentTokenRevoke,
    /// See the groups of devices whose scope one can access.
    DeviceGroupList,
    /// See a group that holds devices of the company.
    DeviceGroupRead,
    /// Create, edit or delete a group of the company's devices, or, for the
    /// instance, one of any devices.
    DeviceGroupManage,
    /// See the exclusions of updates that are assigned to what one can access.
    ExclusionList,
    /// See that an exclusion is assigned to the company or something in it,
    /// or, for the instance, to all companies or a group of them.
    ExclusionRead,
    /// Create an exclusion of updates, to assign it.
    ExclusionCreate,
    /// Assign an exclusion there, and change or delete one that is.
    ExclusionManage,
    /// Have devices of the company look for updates or install them.
    PatchingRun,
    /// Restart devices of the company.
    DeviceRestart,
    /// See policies, and where in one's companies they are assigned.
    PolicyList,
    /// Create, edit or delete a policy, or choose the instance's default:
    /// every company shares them.
    PolicyManage,
    /// Assign a policy to the company or anything in it, or clear it.
    PolicyAssign,
    /// List the alerts of the companies one can access.
    AlertList,
    /// See the company's alerts.
    AlertRead,
    /// Acknowledge or close the company's alerts.
    AlertManage,
    /// See tasks and their versions, and what was scheduled.
    TaskList,
    /// Create, edit or delete a task: it may run in any company.
    TaskManage,
    /// Run a task, or schedule one, on devices of the company.
    TaskRun,
    /// Run a task, or schedule one, on every device there is.
    TaskRunEverywhere,
    /// List the jobs that ran in the companies one can access.
    JobList,
    /// See runs on the company's devices, and what they printed.
    JobRead,
    /// Open a terminal on a device of the company.
    TerminalOpen,
    /// See who opened terminals on the company's devices.
    TerminalRead,
    /// See one's own second-factor status.
    MfaRead,
    /// Set up, confirm or turn off one's own second factor, or get new
    /// recovery codes.
    MfaManage,
    /// Turn off someone else's second factor, for a user who lost theirs.
    UserMfaReset,
    /// Change one's own sign-in password.
    PasswordChangeOwn,
    /// Give someone else a temporary sign-in password.
    UserPasswordReset,
    /// Read the activity log: everything everyone did, in the companies
    /// one may access and outside any.
    ActivityLogRead,
    /// Read the instance settings.
    SettingsRead,
    /// Change the instance settings.
    SettingsUpdate,
    /// Read the password policy, to check a new password before sending it.
    PasswordPolicyRead,
}

/// What the action applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// The instance as a whole: collections and creation.
    Instance,
    /// The session of the given user.
    Session { owner: UserId },
    /// One company.
    Company(CompanyId),
    /// One user account.
    User(UserId),
    /// One custom role.
    Role(RoleId),
    /// One group.
    Group(GroupId),
    /// What a role gives: a built-in role's fixed set, or the custom role's.
    Permissions(PermissionSet),
}

/// The action is not allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not allowed")]
pub struct Denied;

/// Decides whether `actor` may perform `action` on `resource`.
pub fn authorize(actor: &Actor<'_>, action: Action, resource: Resource) -> Result<(), Denied> {
    use Action::*;
    use Permission as P;
    let allowed = match (action, resource) {
        (AdminAccess, Resource::Instance) => actor
            .access
            .permissions
            .iter()
            .any(Permission::is_administration),
        (SessionRead | SessionEnd, Resource::Session { owner }) => owner == actor.user_id,
        (UserList, Resource::Instance) => actor.can(P::UsersManage) || actor.can(P::GroupsManage),
        (UserCreate, Resource::Instance) => actor.can(P::UsersManage),
        (UserUpdate | UserDelete, Resource::User(_)) => actor.can(P::UsersManage),
        (AdministratorManage, Resource::Instance) => actor.can(P::AdministratorsManage),
        // Nobody gives, or acts on, more than they have themselves.
        (RoleAssign, Resource::Permissions(given)) => {
            actor.role.is_admin() || given.is_subset_of(actor.access.permissions)
        }
        (UserAvatarRead, Resource::User(_)) => true,
        (UserAvatarUpdate, Resource::User(user)) => user == actor.user_id,
        (RoleList, Resource::Instance) => actor.can(P::RolesManage) || actor.can(P::UsersManage),
        (RoleCreate, Resource::Instance) => actor.can(P::RolesManage),
        (RoleUpdate | RoleDelete, Resource::Role(_)) => actor.can(P::RolesManage),
        (GroupList, Resource::Instance) => actor.can(P::GroupsManage) || actor.can(P::UsersManage),
        (GroupCreate, Resource::Instance) => actor.can(P::GroupsManage),
        // Administrators change every group; others only the ones they are in.
        (GroupUpdate | GroupDelete, Resource::Group(group)) => {
            actor.role.is_admin()
                || (actor.can(P::GroupsManage) && actor.access.groups.contains(&group))
        }
        (CompanyGrant, Resource::Company(company)) => actor.in_company(company),
        (CompanyGrantAll, Resource::Instance) => actor.access.companies.is_all(),
        (CompanyList, Resource::Instance) => true,
        // Creating needs access to every company, the new one included.
        (CompanyCreate, Resource::Instance) => {
            actor.can(P::CompaniesCreate) && actor.access.companies.is_all()
        }
        (CompanyRead, Resource::Company(company)) => actor.in_company(company),
        (CompanyUpdate, Resource::Company(company)) => {
            actor.can(P::CompaniesEdit) && actor.in_company(company)
        }
        (CompanyArchive, Resource::Company(company)) => {
            actor.can(P::CompaniesArchive) && actor.in_company(company)
        }
        (CompanyLabelCreate, Resource::Instance) => actor.can(P::CompaniesCreate),
        (CompanyLabelManage, Resource::Instance) => actor.can(P::SettingsManage),
        (CompanyFavorite, Resource::Company(company)) => actor.in_company(company),
        // Everyone sees the devices of their companies.
        (DeviceList, Resource::Instance) => true,
        (DeviceRead, Resource::Company(company)) => actor.in_company(company),
        (EnrollmentTokenList, Resource::Instance) => actor.can(P::DevicesManage),
        (
            DeviceUpdate
            | DeviceArchive
            | DeviceRestart
            | EnrollmentTokenCreate
            | EnrollmentTokenRevoke,
            Resource::Company(company),
        ) => actor.can(P::DevicesManage) && actor.in_company(company),
        // One for all companies is everybody's to see.
        (DeviceGroupList | DeviceGroupRead, Resource::Instance) => true,
        (DeviceGroupRead, Resource::Company(company)) => actor.in_company(company),
        (DeviceGroupManage, Resource::Instance) => {
            actor.can(P::DeviceGroupsManage) && actor.access.companies.is_all()
        }
        (DeviceGroupManage, Resource::Company(company)) => {
            actor.can(P::DeviceGroupsManage) && actor.in_company(company)
        }
        // One for all companies is everybody's to see.
        (ExclusionList | ExclusionRead, Resource::Instance) => true,
        (ExclusionRead, Resource::Company(company)) => actor.in_company(company),
        (ExclusionCreate, Resource::Instance) => actor.can(P::PatchingManage),
        (ExclusionManage, Resource::Instance) => {
            actor.can(P::PatchingManage) && actor.access.companies.is_all()
        }
        (ExclusionManage, Resource::Company(company)) => {
            actor.can(P::PatchingManage) && actor.in_company(company)
        }
        (PatchingRun, Resource::Company(company)) => {
            actor.can(P::PatchingManage) && actor.in_company(company)
        }
        (PolicyList | AlertList, Resource::Instance) => true,
        // A policy may be in use in any company, the actor's or not.
        (PolicyManage, Resource::Instance) => {
            actor.can(P::PoliciesManage) && actor.access.companies.is_all()
        }
        (PolicyAssign, Resource::Company(company)) => {
            actor.can(P::PoliciesManage) && actor.in_company(company)
        }
        (AlertRead, Resource::Company(company)) => actor.in_company(company),
        (AlertManage, Resource::Company(company)) => {
            actor.can(P::AlertsManage) && actor.in_company(company)
        }
        (TaskList | JobList, Resource::Instance) => true,
        (TaskManage, Resource::Instance) => {
            actor.can(P::ScriptsManage) && actor.access.companies.is_all()
        }
        (TaskRunEverywhere, Resource::Instance) => {
            actor.can(P::ScriptsRun) && actor.access.companies.is_all()
        }
        (TaskRun, Resource::Company(company)) => {
            actor.can(P::ScriptsRun) && actor.in_company(company)
        }
        (JobRead | TerminalRead, Resource::Company(company)) => actor.in_company(company),
        (TerminalOpen, Resource::Company(company)) => {
            actor.can(P::TerminalConnect) && actor.in_company(company)
        }
        (MfaRead | MfaManage, Resource::User(user)) => user == actor.user_id,
        (UserMfaReset, Resource::User(_)) => actor.can(P::UsersManage),
        (PasswordChangeOwn, Resource::User(user)) => user == actor.user_id,
        // The handler refuses one's own (409): that is a change, with the
        // current password.
        (UserPasswordReset, Resource::User(_)) => actor.can(P::UsersManage),
        (ActivityLogRead, Resource::Instance) => actor.can(P::ActivityLogsView),
        (SettingsRead | SettingsUpdate, Resource::Instance) => actor.can(P::SettingsManage),
        (PasswordPolicyRead, Resource::Instance) => true,
        // Any other pairing is a programming error; deny it.
        _ => false,
    };
    if allowed { Ok(()) } else { Err(Denied) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use model::{CompanyAccess, PermissionSet};

    use super::*;

    fn access(role: Role, companies: CompanyAccess) -> Access {
        Access {
            permissions: role.permissions(PermissionSet::EMPTY),
            companies,
            groups: BTreeSet::new(),
        }
    }

    fn all(role: Role) -> Access {
        access(role, CompanyAccess::All)
    }

    fn actor(role: Role, access: &Access) -> Actor<'_> {
        Actor {
            user_id: UserId::new(),
            role,
            access,
        }
    }

    fn ok(a: &Actor<'_>, action: Action, resource: Resource) -> bool {
        authorize(a, action, resource).is_ok()
    }

    #[test]
    fn companies_follow_permissions_and_access() {
        let acme = CompanyId::new();
        let other = CompanyId::new();
        let only_acme = CompanyAccess::Only([acme].into());

        let admin_access = all(Role::Admin);
        let admin = actor(Role::Admin, &admin_access);
        for action in [
            Action::CompanyRead,
            Action::CompanyUpdate,
            Action::CompanyArchive,
        ] {
            assert!(ok(&admin, action, Resource::Company(other)), "{action:?}");
        }
        assert!(ok(&admin, Action::CompanyCreate, Resource::Instance));

        // Managers work in their companies only, and create none when limited.
        let limited = access(Role::Manager, only_acme.clone());
        let limited = actor(Role::Manager, &limited);
        assert!(ok(&limited, Action::CompanyRead, Resource::Company(acme)));
        assert!(ok(
            &limited,
            Action::CompanyArchive,
            Resource::Company(acme)
        ));
        assert!(!ok(&limited, Action::CompanyRead, Resource::Company(other)));
        assert!(!ok(
            &limited,
            Action::CompanyUpdate,
            Resource::Company(other)
        ));
        assert!(!ok(&limited, Action::CompanyCreate, Resource::Instance));
        let unlimited = all(Role::Manager);
        assert!(ok(
            &actor(Role::Manager, &unlimited),
            Action::CompanyCreate,
            Resource::Instance
        ));

        // A role that only edits does not archive; read-only users only read.
        let edits = Access {
            permissions: PermissionSet::of(&[Permission::CompaniesEdit]),
            companies: only_acme.clone(),
            groups: BTreeSet::new(),
        };
        let editor = actor(Role::Custom(RoleId::new()), &edits);
        assert!(ok(&editor, Action::CompanyUpdate, Resource::Company(acme)));
        assert!(!ok(
            &editor,
            Action::CompanyArchive,
            Resource::Company(acme)
        ));
        let reader_access = access(Role::ReadOnly, only_acme);
        let reader = actor(Role::ReadOnly, &reader_access);
        assert!(ok(&reader, Action::CompanyRead, Resource::Company(acme)));
        assert!(!ok(&reader, Action::CompanyUpdate, Resource::Company(acme)));
        assert!(ok(&reader, Action::CompanyList, Resource::Instance));
        assert!(ok(
            &reader,
            Action::CompanyFavorite,
            Resource::Company(acme)
        ));
        assert!(!ok(
            &reader,
            Action::CompanyFavorite,
            Resource::Company(other)
        ));
        assert!(!ok(&reader, Action::CompanyLabelCreate, Resource::Instance));
        assert!(ok(&admin, Action::CompanyLabelCreate, Resource::Instance));
        assert!(ok(&admin, Action::CompanyLabelManage, Resource::Instance));
        let m = all(Role::Manager);
        let manager = actor(Role::Manager, &m);
        assert!(ok(&manager, Action::CompanyLabelCreate, Resource::Instance));
        assert!(!ok(
            &manager,
            Action::CompanyLabelManage,
            Resource::Instance
        ));
    }

    #[test]
    fn exclusions_need_the_permission_and_access_to_where_they_apply() {
        let (acme, other) = (CompanyId::new(), CompanyId::new());
        let limited = access(Role::Technician, CompanyAccess::Only([acme].into()));
        let limited = actor(Role::Technician, &limited);
        let everywhere = all(Role::Technician);
        let everywhere = actor(Role::Technician, &everywhere);
        let reader = all(Role::ReadOnly);
        let reader = actor(Role::ReadOnly, &reader);
        let create = |a| ok(a, Action::ExclusionCreate, Resource::Instance);
        assert!(create(&limited) && !create(&reader));
        for (actor, place, reads, manages) in [
            (&limited, Resource::Company(acme), true, true),
            (&limited, Resource::Company(other), false, false),
            (&limited, Resource::Instance, true, false),
            (&everywhere, Resource::Instance, true, true),
            (&reader, Resource::Company(acme), true, false),
            (&reader, Resource::Instance, true, false),
        ] {
            assert_eq!(ok(actor, Action::ExclusionRead, place), reads);
            assert_eq!(ok(actor, Action::ExclusionManage, place), manages);
        }
        let run = |a, c| ok(a, Action::PatchingRun, Resource::Company(c));
        assert!(run(&limited, acme) && !run(&limited, other) && !run(&reader, acme));
        let restart = |a, c| ok(a, Action::DeviceRestart, Resource::Company(c));
        assert!(restart(&limited, acme) && !restart(&limited, other) && !restart(&reader, acme));
    }

    #[test]
    fn devices_are_seen_by_all_and_managed_with_the_permission() {
        let acme = CompanyId::new();
        let other = CompanyId::new();
        let only_acme = CompanyAccess::Only([acme].into());
        let manage = [
            Action::DeviceUpdate,
            Action::DeviceArchive,
            Action::EnrollmentTokenCreate,
            Action::EnrollmentTokenRevoke,
        ];

        let t = access(Role::Technician, only_acme.clone());
        let technician = actor(Role::Technician, &t);
        let r = access(Role::ReadOnly, only_acme);
        let reader = actor(Role::ReadOnly, &r);
        for a in [&technician, &reader] {
            assert!(ok(a, Action::DeviceList, Resource::Instance));
            assert!(ok(a, Action::DeviceRead, Resource::Company(acme)));
            assert!(!ok(a, Action::DeviceRead, Resource::Company(other)));
        }
        assert!(ok(
            &technician,
            Action::EnrollmentTokenList,
            Resource::Instance
        ));
        assert!(!ok(
            &reader,
            Action::EnrollmentTokenList,
            Resource::Instance
        ));
        for action in manage {
            assert!(
                ok(&technician, action, Resource::Company(acme)),
                "{action:?}"
            );
            assert!(
                !ok(&technician, action, Resource::Company(other)),
                "{action:?}"
            );
            assert!(!ok(&reader, action, Resource::Company(acme)), "{action:?}");
        }
    }

    #[test]
    fn policies_and_alerts_follow_permissions_and_access() {
        let acme = CompanyId::new();
        let other = CompanyId::new();
        let only_acme = CompanyAccess::Only([acme].into());
        let limited = access(Role::Manager, only_acme.clone());
        let limited = actor(Role::Manager, &limited);
        let everywhere = all(Role::Manager);
        let everywhere = actor(Role::Manager, &everywhere);
        let t = access(Role::Technician, only_acme.clone());
        let technician = actor(Role::Technician, &t);
        let r = access(Role::ReadOnly, only_acme);
        let reader = actor(Role::ReadOnly, &r);

        // Policies belong to every company; assigning is within one.
        assert!(ok(&everywhere, Action::PolicyManage, Resource::Instance));
        for a in [&limited, &technician, &reader] {
            assert!(!ok(a, Action::PolicyManage, Resource::Instance));
            assert!(ok(a, Action::PolicyList, Resource::Instance));
            assert!(ok(a, Action::AlertList, Resource::Instance));
            assert!(ok(a, Action::AlertRead, Resource::Company(acme)));
            assert!(!ok(a, Action::AlertRead, Resource::Company(other)));
        }
        let assigns = |a, company| ok(a, Action::PolicyAssign, Resource::Company(company));
        assert!(assigns(&limited, acme) && !assigns(&limited, other));
        assert!(!assigns(&technician, acme) && !assigns(&reader, acme));

        let manages = |a, company| ok(a, Action::AlertManage, Resource::Company(company));
        assert!(manages(&limited, acme) && manages(&technician, acme));
        assert!(!manages(&technician, other) && !manages(&reader, acme));
    }

    #[test]
    fn access_is_granted_only_from_what_one_has() {
        let acme = CompanyId::new();
        let other = CompanyId::new();
        let m = access(Role::Manager, CompanyAccess::Only([acme].into()));
        let manager = actor(Role::Manager, &m);
        assert!(ok(&manager, Action::CompanyGrant, Resource::Company(acme)));
        assert!(!ok(
            &manager,
            Action::CompanyGrant,
            Resource::Company(other)
        ));
        assert!(!ok(&manager, Action::CompanyGrantAll, Resource::Instance));
        let a = all(Role::Manager);
        assert!(ok(
            &actor(Role::Manager, &a),
            Action::CompanyGrantAll,
            Resource::Instance
        ));
    }

    #[test]
    fn administration_by_role() {
        let user = Resource::User(UserId::new());
        let cases = [
            (Role::Admin, true, true, true),
            (Role::Manager, true, true, false),
            (Role::Technician, false, false, false),
            (Role::ReadOnly, false, false, false),
        ];
        for (role, admin_area, users, roles_and_admins) in cases {
            let a = all(role);
            let a = actor(role, &a);
            assert_eq!(
                ok(&a, Action::AdminAccess, Resource::Instance),
                admin_area,
                "{role:?}"
            );
            assert_eq!(
                ok(&a, Action::UserCreate, Resource::Instance),
                users,
                "{role:?}"
            );
            assert_eq!(ok(&a, Action::UserUpdate, user), users, "{role:?}");
            assert_eq!(ok(&a, Action::UserDelete, user), users, "{role:?}");
            assert_eq!(
                ok(&a, Action::RoleList, Resource::Instance),
                users,
                "{role:?}"
            );
            assert_eq!(
                ok(&a, Action::RoleCreate, Resource::Instance),
                roles_and_admins,
                "{role:?}"
            );
            assert_eq!(
                ok(&a, Action::AdministratorManage, Resource::Instance),
                roles_and_admins,
                "{role:?}"
            );
        }
    }

    #[test]
    fn custom_roles_get_exactly_their_permissions() {
        let role = Role::Custom(RoleId::new());
        let a = Access {
            permissions: PermissionSet::of(&[Permission::ActivityLogsView]),
            companies: CompanyAccess::All,
            groups: BTreeSet::new(),
        };
        let a = actor(role, &a);
        assert!(ok(&a, Action::AdminAccess, Resource::Instance));
        assert!(ok(&a, Action::ActivityLogRead, Resource::Instance));
        assert!(!ok(&a, Action::UserList, Resource::Instance));
        assert!(!ok(&a, Action::SettingsRead, Resource::Instance));
        assert!(!ok(&a, Action::CompanyCreate, Resource::Instance));
    }

    #[test]
    fn managers_change_only_their_own_groups() {
        let mine = GroupId::new();
        let theirs = GroupId::new();
        let mut m = all(Role::Manager);
        m.groups.insert(mine);
        let manager = actor(Role::Manager, &m);
        assert!(ok(&manager, Action::GroupCreate, Resource::Instance));
        assert!(ok(&manager, Action::GroupUpdate, Resource::Group(mine)));
        assert!(!ok(&manager, Action::GroupUpdate, Resource::Group(theirs)));
        assert!(!ok(&manager, Action::GroupDelete, Resource::Group(theirs)));
        let a = all(Role::Admin);
        assert!(ok(
            &actor(Role::Admin, &a),
            Action::GroupDelete,
            Resource::Group(theirs)
        ));
        // A member of the group without the permission cannot change it.
        let mut t = all(Role::Technician);
        t.groups.insert(mine);
        assert!(!ok(
            &actor(Role::Technician, &t),
            Action::GroupUpdate,
            Resource::Group(mine)
        ));
    }

    #[test]
    fn sessions_and_pictures_belong_to_their_owner() {
        let r = all(Role::ReadOnly);
        let m = actor(Role::ReadOnly, &r);
        let a = all(Role::Admin);
        let admin = actor(Role::Admin, &a);
        let own = Resource::Session { owner: m.user_id };
        assert!(ok(&m, Action::SessionRead, own));
        assert!(ok(&m, Action::SessionEnd, own));
        // Not even an admin acts on someone else's session through these actions.
        assert!(!ok(&admin, Action::SessionEnd, own));
        assert!(ok(
            &m,
            Action::UserAvatarRead,
            Resource::User(UserId::new())
        ));
        assert!(ok(&m, Action::UserAvatarUpdate, Resource::User(m.user_id)));
        assert!(!ok(
            &admin,
            Action::UserAvatarUpdate,
            Resource::User(m.user_id)
        ));
    }

    #[test]
    fn second_factor_is_ones_own_and_reset_needs_user_management() {
        let other = Resource::User(UserId::new());
        for role in [Role::Admin, Role::Manager, Role::Technician, Role::ReadOnly] {
            let a = all(role);
            let a = actor(role, &a);
            let own = Resource::User(a.user_id);
            assert!(ok(&a, Action::MfaRead, own), "{role:?}");
            assert!(ok(&a, Action::MfaManage, own), "{role:?}");
            // Nobody, an administrator included, manages someone else's factor.
            assert!(!ok(&a, Action::MfaRead, other), "{role:?}");
            assert!(!ok(&a, Action::MfaManage, other), "{role:?}");
            assert_eq!(
                ok(&a, Action::UserMfaReset, other),
                matches!(role, Role::Admin | Role::Manager),
                "{role:?}"
            );
            assert_eq!(
                ok(&a, Action::SettingsRead, Resource::Instance),
                role == Role::Admin,
                "{role:?}"
            );
            assert_eq!(
                ok(&a, Action::SettingsUpdate, Resource::Instance),
                role == Role::Admin,
                "{role:?}"
            );
            assert!(ok(&a, Action::PasswordPolicyRead, Resource::Instance));
        }
        let custom = Access {
            permissions: PermissionSet::of(&[Permission::UsersManage]),
            companies: CompanyAccess::All,
            groups: BTreeSet::new(),
        };
        let c = actor(Role::Custom(RoleId::new()), &custom);
        assert!(ok(&c, Action::UserMfaReset, other));
        assert!(!ok(&c, Action::SettingsRead, Resource::Instance));
        assert!(!ok(&c, Action::MfaRead, Resource::Instance));
        assert!(!ok(&c, Action::SettingsUpdate, other));
    }

    #[test]
    fn passwords_are_changed_by_their_owner_and_reset_by_user_managers() {
        for role in [Role::Admin, Role::Manager, Role::Technician, Role::ReadOnly] {
            let a = all(role);
            let a = actor(role, &a);
            let own = Resource::User(a.user_id);
            let other = Resource::User(UserId::new());
            assert!(ok(&a, Action::PasswordChangeOwn, own), "{role:?}");
            assert!(!ok(&a, Action::PasswordChangeOwn, other), "{role:?}");
            assert_eq!(
                ok(&a, Action::UserPasswordReset, other),
                matches!(role, Role::Admin | Role::Manager),
                "{role:?}"
            );
        }
    }

    #[test]
    fn roles_are_given_only_within_ones_own_permissions() {
        let manager = all(Role::Manager);
        let manager = actor(Role::Manager, &manager);
        let only_users = Access {
            permissions: PermissionSet::of(&[Permission::UsersManage]),
            companies: CompanyAccess::All,
            groups: BTreeSet::new(),
        };
        let custom = actor(Role::Custom(RoleId::new()), &only_users);
        let admin = all(Role::Admin);
        let admin = actor(Role::Admin, &admin);
        let of = |role: Role| Resource::Permissions(role.permissions(PermissionSet::EMPTY));
        let own = Resource::Permissions(PermissionSet::of(&[Permission::UsersManage]));
        for role in [Role::Manager, Role::Technician] {
            assert!(!ok(&custom, Action::RoleAssign, of(role)), "{role:?}");
            assert!(ok(&manager, Action::RoleAssign, of(role)), "{role:?}");
        }
        assert!(ok(&custom, Action::RoleAssign, of(Role::ReadOnly)));
        assert!(ok(&custom, Action::RoleAssign, own));
        assert!(!ok(&manager, Action::RoleAssign, of(Role::Admin)));
        for role in [Role::Admin, Role::Manager, Role::ReadOnly] {
            assert!(ok(&admin, Action::RoleAssign, of(role)), "{role:?}");
        }
        // One more permission than the actor has is too many.
        let more = PermissionSet::of(&[Permission::UsersManage, Permission::GroupsManage]);
        assert!(!ok(
            &custom,
            Action::RoleAssign,
            Resource::Permissions(more)
        ));
    }

    #[test]
    fn mismatched_pairs_are_denied() {
        let a = all(Role::Admin);
        let a = actor(Role::Admin, &a);
        assert!(!ok(
            &a,
            Action::CompanyCreate,
            Resource::Company(CompanyId::new())
        ));
        assert!(!ok(&a, Action::SessionRead, Resource::Instance));
        assert!(!ok(&a, Action::GroupUpdate, Resource::Instance));
    }
}
