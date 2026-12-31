# Changelog

All notable changes to Outpost are recorded here. Add entries under
`Unreleased`; `ci/version.sh prepare X.Y.Z` turns that section into a release.

## Unreleased

- **Policies & Packages** is one page with the tabs Policies, Packages and Assignments. All
  policies are in one list with their type, and packages are given to sites on Assignments,
  to several at once if you like. The old addresses lead to the new ones.
- Companies show when they were created and last updated.
- A device's Overview has what the device is on the left, now with its hardware, addresses and
  volumes, and its alerts and charts on the right. Its package and policies are on the new
  **Settings** tab.
- Devices are searched by company, site, last user, serial number, address, system and model,
  not only by name. The search box suggests what it finds; what you choose stays beside it
  until you take it off.
- A device's inventory also has its TPM, graphics cards, what is attached, its own user accounts and
  what it shares, and for each network adapter its subnet, gateway and DHCP lease. Windows tells
  all of it, macOS and Linux what they have an equivalent for.
- **Views** of the device tables: choose and order the columns, put conditions on any of them,
  and set the density, the rows, the order and how often it loads again. A star makes a view a
  tab, and one can open first. They are yours alone.
- **Uninstall Agent**, in the **Manage** menu and on a device's page, removes Outpost from
  devices, which then leave the list. One that is offline is waited for, and **Cancel
  Uninstall** takes the order back until the device has started.
- A friendly name is edited with the pencil that appears beside it. **Add to Group** and
  **Remove from Group** left the **Manage** menu: a group's own page does both.
- Credentials that are removed under **Remote Sessions** are deleted from the device as well: its
  agent had never been given that order.
- **Send To Screen** no longer gives up on a slow device that takes more than two seconds to show the user
  name, tries once more if the name went nowhere, and types no password if the name
  did not arrive, as far as the program there says what its fields hold.
- What you type in the viewer reaches the device: Windows had not given the viewer any
  key at all.
- The viewer says why while typing does nothing on the device, as when a question is open
  or its window is not in front. Its statistics count the keys that were sent and those the
  device has confirmed.
- **Block Guest Input** also stops what Windows' own block may let through, as from some
  laptops' touchpads. Looking whether the block still holds cannot change it any more.
- The viewer's toolbar opens its panels when you point at an icon. A click keeps one open.
- **Full Screen** and **Statistics** are beside **Share My Desktop** in the **View** panel.
- A card in the corner of the picture says how far file transfers are, without opening the
  **File Transfer** panel.
- Files dropped onto the picture go to the desktop, the folder's window or the folder's icon
  they are dropped on, without asking for the folder first.
- A picture copied in the first moment of a session is shared, also before the device has said
  what it can do.
- A file that was being sent when the connection was lost could now and then fail once it
  was back.
- `OUTPOST_LOG=debug` has the agents write more to their log, and `OUTPOST_LOG_FILE` has
  the viewer write one.
- A device says what it can do in a remote session and why not, and whether its screen can
  be shown at all. The **Remote** menu, the device's page and the viewer give that reason
  instead of offering something that fails.
- **Outpost Viewer for Linux** (x86_64), as `.deb`, `.rpm` or one file that needs nothing
  installed, on X11 and Wayland. It does what the one for Windows does, updates itself unless a package manager
  has it, and the web page offers it to whoever visits from Linux.
- **Remote desktop to Linux devices with X11**, without a question at the device, and to its login
  screen too: screens, mouse and keyboard, clipboard, sound, files, credentials,
  screenshots and Share My Desktop. A device without a desktop says so.
- **Remote desktop to Linux devices with Wayland** (GNOME and KDE Plasma), once somebody at the device
  has allowed it: the desktop asks them the first time and remembers the answer. The viewer
  says what it waits for.
- Linux devices whose graphics adapter encodes H.264 through VA-API do, and the viewer for Linux has
  the adapter decode where it can. Without either they do as before.
- **Share My Desktop** from a Linux computer with Wayland, whose desktop asks what to show.
- The viewer's packages for Linux ask for the libraries it needs, and the viewer names one
  that is missing instead of just ending.
- Remote desktop on macOS, with a viewer for Macs, is built and tested but **not available yet**: it
  waits for Outpost's signature with Apple.
- The question before a restart also says if somebody has to unlock the device at its own keyboard
  afterwards.
- The viewer for Linux finds a typeface on every distribution, not only Debian's.
- **Communicator** is a fourth type of policy, with a slot in every package: what the person at a
  device sees of Outpost. Its page shows a preview of what it says.
- **An icon in the tray** of whoever is signed in to a device, on Windows and on Linux desktops that
  have a tray, where the Communicator policy asks for it: about this device, how to reach
  you, and your links. A device that cannot show it says why on its Settings tab.
- **Whoever is at a device can be asked before a remote session**, and told about it: the Communicator
  policy says whether they are asked, how long they have and what follows from no answer, and whether
  they see a notice, a bar with who is connected, and a button that ends the session. Nothing of the
  device is shown, sent or used before they allow it, and the device sees to that itself. The session's
  record says who was asked, what they answered, and whether they ended it. A device whose agent is too
  old to ask gets no session while its policy asks for one.
- **Hypervisors** are a device type of their own, beside desktop and server: Proxmox VE, and Windows
  Server with the Hyper-V role. Their page has a tab **Virtual Machines** with what runs on
  them: state, processors, memory, storage, uptime and operating system. One that has an
  agent leads to its own page, which names its hypervisor, and so does the new column
  **Hypervisor** of the device tables. Hypervisors keep the policies, groups and scripts
  that servers have.
- A device's inventory has its **System UUID**.
- **Send To Screen** types no password when only the beginning of the user name has arrived.
- A Linux device takes on policies, tasks, terminals and updates while somebody is signed in. Its agent could stop
  listening to the server until that person signed out, although it was shown as online.
- The install script says what to set when the reverse proxy is on another machine, and
  how to let it through `firewalld` where that is running.

## 0.1.0 - 2026-12-30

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
- A company's sites can be added, changed and deleted on its Sites tab.
- The sidebar is now Dashboard, Clients, Endpoints, Alerts, Automations, Patching and
  Settings. Signing in leads to the dashboard. The administration pages moved from
  `/admin` to `/settings`, and Companies is under Clients.
- Monitoring (milestone M2): every device reports CPU, memory, disks and network, shown
  live and as history for up to 30 days on its page, and its hardware and installed
  software. What it measures while the server cannot be reached is delivered later.
- Policies say which features a device has. Packages bundle them
  and are assigned to sites.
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
- Patching (milestone M4): Windows devices are assessed for the updates they need, and
  download, install and restart on the schedules of an update policy, one for desktops and
  one for servers, also while they are offline. Windows' own automatic updating is off
  meanwhile. When Outpost stops patching a device or is removed from it, every setting of
  Windows Update is what it was before.
- Updates and Update History show every device's updates and installs, and a device's
  Patching tab its compliance and schedule. Assessing, installing and restarting can also
  be done by hand.
- Exclusions keep KBs from being installed on companies, sites, groups or devices.
- Groups of devices, at `/groups`: static ones, and dynamic ones that hold every device
  matching their rules. They filter the Devices page and are targets of tasks and
  exclusions. The new permission is `device_groups.manage`.
- Policies can warn about updates that have been missing, and restarts that have been
  pending, for a number of days.
- Remote desktop (first version): see and use the screen of a Windows device in Outpost
  Viewer, a program for Windows that needs no installer and updates itself. It shows the
  sign-in screen and elevation prompts, sends Ctrl+Alt+Del, comes back after a lost
  connection and is encrypted between viewer and device. Every session is on record, on the
  device's Remote Sessions tab.
- Remote desktop shows all of a device's monitors at once or one of them, and any of them in
  a window of its own. The View panel also has the quality, the zoom and the logon sessions
  on the device.
- During a remote desktop session: share the clipboard, type it as keystrokes, block the
  device's own mouse and keyboard, blank its screens, keep it awake, only watch, and restart
  it, also into safe mode, with the picture coming back by itself. All of it is undone when
  the session ends, and what was used is on the session's page.
- Remote desktop works on Windows Server without Media Foundation, with a codec of
  Outpost's own.
- The viewer uses less than half the memory it did.
- File Transfer in a remote desktop session: files and folders of any size, both ways, also by
  dropping them onto the window. A transfer goes on after a lost connection or a restart.
- Credentials can be stored on a device, for one technician only and never on the server, and
  typed into its sign-in screen. The device's Remote Sessions tab says who has some there.
- Print from the device on the technician's printer, hear what the device plays, show the
  technician's monitor or a window to the person at the device, and take screenshots at full
  resolution.
- The shared clipboard carries pictures as well as text.
- A session's page lists what was transferred, printed, shared and stored; transfers are in
  the Activity Logs.
- The server may hold up to 65,536 open files, for the agents' connections.
- A server short of memory no longer calls a right password wrong when signing in; it
  answers with an error.
