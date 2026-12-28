// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  IconBell,
  IconCategory,
  IconDatabaseExport,
  IconDatabaseImport,
  IconHistory,
  IconLayoutSidebar,
  IconListCheck,
  IconProgressCheck,
  IconSettings,
  IconUserShield,
  IconUsers,
  IconUsersGroup,
} from "@tabler/icons-react";
import { can, type ServerPermission } from "../auth/permissions";

/** The headers of the settings pages, in order. */
export const ADMIN_SECTIONS = ["Management", "Settings"] as const;

export type AdminSection = (typeof ADMIN_SECTIONS)[number];

export interface AdminPage {
  label: string;
  to:
    | "/settings/general"
    | "/settings/alerts"
    | "/settings/tasks"
    | "/settings/users"
    | "/settings/roles"
    | "/settings/groups"
    | "/settings/activity-logs"
    | "/settings/import"
    | "/settings/export"
    | "/settings/company-sidebar"
    | "/settings/company-types"
    | "/settings/company-statuses";
  icon: typeof IconSettings;
  /** The header it is listed under. */
  section: AdminSection;
  /** Shown only to users with this permission. */
  requires: ServerPermission;
}

/** Settings' pages, in the order listed. Adding one is one entry here. */
export const ADMIN_PAGES: readonly AdminPage[] = [
  {
    label: "Users",
    to: "/settings/users",
    icon: IconUsers,
    requires: "users.manage",
    section: "Management",
  },
  {
    label: "Roles",
    to: "/settings/roles",
    icon: IconUserShield,
    requires: "roles.manage",
    section: "Management",
  },
  {
    label: "Groups",
    to: "/settings/groups",
    icon: IconUsersGroup,
    requires: "groups.manage",
    section: "Management",
  },
  {
    label: "Activity Logs",
    to: "/settings/activity-logs",
    icon: IconHistory,
    requires: "activity_logs.view",
    section: "Management",
  },
  {
    label: "Import Data",
    to: "/settings/import",
    icon: IconDatabaseImport,
    requires: "data.import",
    section: "Management",
  },
  {
    label: "Export Data",
    to: "/settings/export",
    icon: IconDatabaseExport,
    requires: "data.export",
    section: "Management",
  },
  {
    label: "General",
    to: "/settings/general",
    icon: IconSettings,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Alerts",
    to: "/settings/alerts",
    icon: IconBell,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Tasks",
    to: "/settings/tasks",
    icon: IconListCheck,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Company Sidebar",
    to: "/settings/company-sidebar",
    icon: IconLayoutSidebar,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Company Types",
    to: "/settings/company-types",
    icon: IconCategory,
    requires: "settings.manage",
    section: "Settings",
  },
  {
    label: "Company Statuses",
    to: "/settings/company-statuses",
    icon: IconProgressCheck,
    requires: "settings.manage",
    section: "Settings",
  },
];

/** The Settings pages a user with `permissions` may open. */
export function adminPagesFor(permissions: readonly ServerPermission[]): AdminPage[] {
  return ADMIN_PAGES.filter((page) => can(permissions, page.requires));
}
