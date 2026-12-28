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
  /** The default company sidebar; companies' own are under companySidebars. */
  defaultSidebar: ["settings", "company-sidebar"],
  users: ["users"],
  roles: ["roles"],
  groups: ["groups"],
  /** Every company the user can access, for pickers; also the prefix of the keys below. */
  companies: ["companies"],
  companyPages: ["companies", "page"],
  companyShortcuts: ["companies", "shortcuts"],
  companyDetails: ["companies", "detail"],
  /** The sidebar a company shows, by company short id. */
  companySidebars: ["companies", "sidebar"],
  /** A company's home page and its activity feed, by company short id. */
  companyHome: ["companies", "home"],
  companyActivity: ["companies", "activity"],
  /** A company's sites with their addresses, by company id. */
  companySites: ["companies", "sites"],
  companyTypes: ["company-types"],
  companyStatuses: ["company-statuses"],
  /** Devices: the prefix of the lists and of one device, by short id. */
  devices: ["devices"],
  devicePages: ["devices", "page"],
  deviceDetails: ["devices", "detail"],
  enrollmentTokens: ["enrollment-tokens"],
  /** Settings' Activity Logs: a page of them by filter, and the kinds of action. */
  activityLog: ["activity-log"],
  activityLogCategories: ["activity-log", "categories"],
} as const;
