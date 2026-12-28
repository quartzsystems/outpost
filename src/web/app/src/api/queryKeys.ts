// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/** Every TanStack Query key, in one place. */
export const queryKeys = {
  session: ["session"],
  /** The signed-in user's own sessions, for their list. */
  mySessions: ["my-sessions"],
  passwordPolicy: ["password-policy"],
  securitySettings: ["settings", "security"],
  /** The instance's look, for everyone; brandingSettings adds the site URL. */
  branding: ["branding"],
  brandingSettings: ["settings", "branding"],
  emailSettings: ["settings", "email"],
  /** The default organization sidebar; organizations' own are under organizationSidebars. */
  defaultSidebar: ["settings", "organization-sidebar"],
  users: ["users"],
  roles: ["roles"],
  groups: ["groups"],
  /** Every organization the user can access, for pickers; also the prefix of the keys below. */
  organizations: ["organizations"],
  organizationPages: ["organizations", "page"],
  organizationShortcuts: ["organizations", "shortcuts"],
  organizationDetails: ["organizations", "detail"],
  /** The sidebar an organization shows, by organization short id. */
  organizationSidebars: ["organizations", "sidebar"],
  /** An organization's home page and its activity feed, by organization short id. */
  organizationHome: ["organizations", "home"],
  organizationActivity: ["organizations", "activity"],
  organizationTypes: ["organization-types"],
  organizationStatuses: ["organization-statuses"],
  /** Admin's Activity Logs: a page of them by filter, and the kinds of action. */
  activityLog: ["activity-log"],
  activityLogCategories: ["activity-log", "categories"],
} as const;
