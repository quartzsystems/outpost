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
- Monitoring (milestone M2): every device reports CPU, memory, disks and network, shown
  live and as history for up to 30 days on its page, and its hardware and installed
  software. What it measures while the server cannot be reached is delivered later.
- Policies say what to check on a device and which features it has. They are assigned to
  a company, a site or a device, and the nearest one applies.
- Alerts open when a check fails (CPU, memory, disk space, a service, offline) and close
  when it passes again. They can be acknowledged or closed by hand, with the new
  permission `alerts.manage`, and send email to the addresses under Settings, Alerts.
- Tasks (milestone M3), under Automations: Bash, Batch and PowerShell scripts, and tasks
  built row by row in the Script Editor, with parameters, conditions and loops. They run
  on the devices you select, exactly once, with their output shown as it appears. Devices
  that are offline run them when they return.
- Scheduled Tasks run a task once at a set time or repeatedly, on devices, a site, a
  company or all of them. Task History shows everything that ran and how it ended.
- A terminal on a device, in the browser, from its Remote button.
- Policies can turn Scripts and Terminal off. The new permissions are `scripts.manage` and
  `terminal.connect`. Devices do only what the server has signed.
- Device Groups is now called Groups, at `/groups`.
- The server may hold up to 65,536 open files, for the agents' connections.
- A server short of memory no longer calls a right password wrong when signing in; it
  answers with an error.
