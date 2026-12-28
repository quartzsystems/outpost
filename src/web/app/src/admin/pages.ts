// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  IconCategory,
  IconDatabaseExport,
  IconDatabaseImport,
  IconHistory,
  IconLayoutSidebar,
  IconProgressCheck,
  IconSettings,
  IconUserShield,
  IconUsers,
  IconUsersGroup,
} from "@tabler/icons-react";
import { can, type ServerPermission } from "../auth/permissions";

/** The headers of Admin in the sidebar, in order. */
export const ADMIN_SECTIONS = ["Management", "Settings"] as const;

export type AdminSection = (typeof ADMIN_SECTIONS)[number];

export interface AdminPage {
  label: string;
  to:
    | "/admin/settings"
    | "/admin/users"
    | "/admin/roles"
    | "/admin/groups"
    | "/admin/activity-logs"
    | "/admin/import"
    | "/admin/export"
    | "/admin/organization-sidebar"
    | "/admin/organization-types"
    | "/admin/organization-statuses";
  icon: typeof IconSettings;
  /** The sidebar header it is listed under. */
  section: AdminSection;
  /** Shown only to users with this permission. */
  requires: ServerPermission;
}

/** Admin's pages, in the sidebar's order. Adding one is one entry here. */
export const ADMIN_PAGES: readonly AdminPage[] = [
  {
    label: "Users",
    to: "/admin/users",
    icon: IconUsers,
    requires: "users.manage",
    section: "Management",
  },
  {
    label: "Roles",
    to: "/admin/roles",
    icon: IconUserShield,
    requires: "roles.manage",
    section: "Management",
  },
  {
    label: "Groups",
    to: "/admin/groups",
    icon: IconUsersGroup,
    requires: "groups.manage",
    section: "Management",
  },
  {
    label: "Activity Logs",
    to: "/admin/activity-logs",
    icon: IconHistory,
    requires: "activity_logs.view",
    section: "Management",
  },
  {
    label: "Import Data",
    to: "/admin/import",
    icon: IconDatabaseImport,
    requires: "data.import",
    section: "Management",
  },
  {
    label: "Export Data",
    to: "/admin/export",
    icon: IconDatabaseExport,
    requires: "data.export",
    section: "Management",
  },
  {
    label: "Settings",
    to: "/admin/settings",
    icon: IconSettings,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Organization Sidebar",
    to: "/admin/organization-sidebar",
    icon: IconLayoutSidebar,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Organization Types",
    to: "/admin/organization-types",
    icon: IconCategory,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Organization Statuses",
    to: "/admin/organization-statuses",
    icon: IconProgressCheck,
    requires: "settings.manage",
    section: "Settings",
  },
];

/** The Admin pages a user with `permissions` may open. */
export function adminPagesFor(permissions: readonly ServerPermission[]): AdminPage[] {
  return ADMIN_PAGES.filter((page) => can(permissions, page.requires));
}
