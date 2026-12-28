// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// How roles and permissions are named and described. The server knows them by
// key only; every word the user reads is here.

import type { Schemas } from "../api/client";
import type { ServerPermission } from "../auth/permissions";

export type RoleKey = Schemas["RoleView"];
export type BuiltInRoleKey = Exclude<RoleKey, "custom">;

interface Described {
  label: string;
  description: string;
}

/** The built-in roles, from most to least powerful. */
export const BUILT_IN_ROLES: Readonly<Record<BuiltInRoleKey, Described>> = {
  admin: {
    label: "Administrator",
    description: "Full control of Outpost, every company and all settings.",
  },
  manager: {
    label: "Manager",
    description: "Everything an administrator can do, except change settings, roles and administrators.",
  },
  technician: {
    label: "Technician",
    description:
      "Manages devices and patching, runs tasks and connects remotely in their companies.",
  },
  read_only: {
    label: "Read-only",
    description: "Views their companies and changes nothing.",
  },
};

export const BUILT_IN_ORDER: readonly BuiltInRoleKey[] = [
  "admin",
  "manager",
  "technician",
  "read_only",
];

interface PermissionInfo extends Described {
  key: ServerPermission;
}

export interface PermissionSection {
  title: string;
  /** Applies to every permission in the section. */
  note?: string;
  /** Only administrators have these; custom roles cannot. */
  administratorOnly?: boolean;
  permissions: readonly PermissionInfo[];
}

/** Every permission, grouped as the role pages show them. */
export const PERMISSION_SECTIONS: readonly PermissionSection[] = [
  {
    title: "Devices",
    note: "In the companies they can access.",
    permissions: [
      {
        key: "devices.manage",
        label: "Manage Devices",
        description: "Add, edit and remove devices and enrollment tokens.",
      },
      {
        key: "device_groups.manage",
        label: "Manage Groups",
        description:
          "Create, change and delete groups of devices. Groups of all companies need access to all of them.",
      },
      {
        key: "scripts.run",
        label: "Run Tasks",
        description: "Run tasks on devices, now or on a schedule.",
      },
      {
        key: "scripts.manage",
        label: "Manage Tasks",
        description: "Create, change and delete tasks. Needs access to all companies.",
      },
      {
        key: "terminal.connect",
        label: "Open Terminals",
        description: "Open a terminal on devices.",
      },
      {
        key: "remote.connect",
        label: "Connect Remotely",
        description: "Start remote desktop sessions.",
      },
      {
        key: "patching.manage",
        label: "Manage Patching",
        description: "Approve and schedule updates.",
      },
      {
        key: "policies.manage",
        label: "Manage Policies",
        description: "Assign packages of policies to sites. Changing policies and packages needs access to all companies.",
      },
      {
        key: "alerts.manage",
        label: "Manage Alerts",
        description: "Acknowledge and close alerts.",
      },
    ],
  },
  {
    title: "Companies",
    permissions: [
      {
        key: "companies.create",
        label: "Create",
        description: "Add companies. Needs access to all companies.",
      },
      {
        key: "companies.edit",
        label: "Edit",
        description: "Rename the companies they can access.",
      },
      {
        key: "companies.archive",
        label: "Archive",
        description: "Archive the companies they can access.",
      },
    ],
  },
  {
    title: "Administration",
    permissions: [
      {
        key: "users.manage",
        label: "Manage Users",
        description: "Add, edit and delete users, except administrators.",
      },
      {
        key: "groups.manage",
        label: "Manage User Groups",
        description: "Create groups of users, and edit the ones they belong to.",
      },
      { key: "activity_logs.view", label: "View Activity Logs", description: "See who did what." },
      {
        key: "data.import",
        label: "Import Data",
        description: "Bring in data from elsewhere. Needs access to all companies.",
      },
    ],
  },
  {
    title: "Administrators Only",
    administratorOnly: true,
    permissions: [
      { key: "data.export", label: "Export Data", description: "Export everything." },
      { key: "roles.manage", label: "Manage Roles", description: "Create and change custom roles." },
      {
        key: "settings.manage",
        label: "Change Settings",
        description: "Change how Outpost works for everyone.",
      },
      {
        key: "administrators.manage",
        label: "Manage Administrators",
        description: "Make, change and delete administrators.",
      },
    ],
  },
];

/** The permissions a custom role may have. */
export const GRANTABLE: readonly ServerPermission[] = PERMISSION_SECTIONS.filter(
  (s) => s.administratorOnly !== true,
).flatMap((s) => s.permissions.map((p) => p.key));

/** How many of the grantable permissions a list has, for summaries. */
export const GRANTABLE_COUNT = GRANTABLE.length;
