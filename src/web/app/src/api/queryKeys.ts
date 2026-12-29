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
  alertSettings: ["settings", "alerts"],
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
  /** What a device measured, by device id: samples as they come, and history. */
  samples: ["samples"],
  metrics: ["metrics"],
  hardware: ["hardware"],
  software: ["software"],
  /** Policies with the packages that hold them: the prefix of the key below. */
  policies: ["policies"],
  policyDetails: ["policies", "detail"],
  /** Packages: the prefix of the keys below. */
  packages: ["packages"],
  packageDetails: ["packages", "detail"],
  /** Which package each site has, by company id or for all. */
  sitePackages: ["packages", "sites"],
  /** Groups of devices: the prefix of one by short id, and what uses one, a device's and previews. */
  deviceGroups: ["device-groups"],
  deviceGroupDetails: ["device-groups", "detail"],
  deviceGroupUsers: ["device-groups", "users"],
  groupsOfDevice: ["device-groups", "device"],
  deviceGroupPreviews: ["device-groups", "preview"],
  alerts: ["alerts"],
  /** Tasks: the prefix of the list, one task, and its versions. */
  tasks: ["tasks"],
  taskDetails: ["tasks", "detail"],
  taskVersions: ["tasks", "versions"],
  taskSettings: ["settings", "tasks"],
  /** Jobs: the prefix of the pages, one job by short id, and who started any. */
  jobs: ["jobs"],
  jobPages: ["jobs", "page"],
  jobDetails: ["jobs", "detail"],
  jobStarters: ["jobs", "starters"],
  /** Updates on devices: the prefix of the pages, and of how one device stands, by its id. */
  updates: ["updates"],
  deviceUpdates: ["updates", "device"],
  exclusions: ["exclusions"],
  /** Runs: the prefix of a job's, a device's and single ones. */
  runs: ["runs"],
  runDetails: ["runs", "detail"],
  /** What runs printed, by run id. */
  runOutput: ["run-output"],
  scheduledTasks: ["scheduled-tasks"],
  /** Settings' Activity Logs: a page of them by filter, and the kinds of action. */
  activityLog: ["activity-log"],
  activityLogCategories: ["activity-log", "categories"],
} as const;
