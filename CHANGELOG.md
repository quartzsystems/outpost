# Changelog

All notable changes to Outpost are recorded here. Add entries under
`Unreleased`; `ci/version.sh prepare X.Y.Z` turns that section into a release.

## Unreleased

- The Outpost server foundation (milestone M0): sign-in with two-factor
  authentication and password reset by email, users, roles, groups,
  companies, activity logs, branding and email settings, and packages that
  install, update and uninstall with one command.
- Devices (milestone M1): agents for Windows, macOS and Linux that are added with one
  command or an installer from Download Agent, connect to the server, show online
  or offline as it happens, report what the device is, and update themselves to the
  server's version, going back if a new one does not work.
- Enrollment tokens that belong to a site and run out, and archiving a device, which
  locks it out.
- A company's sites can be added, changed and deleted on its Sites page.
- The sidebar is now Dashboard, Clients, Endpoints, Alerts, Automations, Patching and
  Settings. Signing in leads to the dashboard. The administration pages moved from
  `/admin` to `/settings`, and the companies list to `/clients`.
- The server may hold up to 65,536 open files, for the agents' connections.
