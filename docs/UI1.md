# HANDOFF UI1: web UI adjustments

The user has used Outpost 0.1.0 and wants the web UI arranged differently in
several places. Most of it is web UI only. Two parts reach further: a larger
Inventory needs the agent to collect more, and uninstalling an agent from the
web UI needs a new order from the server to the agent.

`docs/M0.md` to `docs/M4.md`, `docs/R0.md` to `docs/R2.md` and `docs/R2A.md`
(each with its "What changed" section) and `CLAUDE.md` describe the repository
as it stands. Everything in them still holds unless this handoff says
otherwise. This handoff was written against `main` at `f84550b`, while R2A was
still being built. **Finish R2A first.** UI1 changes nothing in the viewer.

Where the user showed another product as the model, only the arrangement
matters: copy no colors, icons or wording from any other product, and do not
name one.

## 1. Goal

1. **Policies & Packages:** one sidebar item and one page with the tabs
   Policies, Packages and Assignments.
2. **Device table views:** people make their own views of the device tables
   and put them on the page as tabs.
3. **Search by anything** in the device tables, with grouped suggestions.
4. **Friendly name:** a pencil that appears on hover.
5. **Manage menu:** Uninstall Agent added; the two group entries removed.
6. **Device page:** one Device column on the left, charts on the right, and a
   Settings tab.
7. **Inventory:** six more sections, in two halves.
8. **Companies table:** Created On and Updated On.

## 2. Working rules

All rules of `CLAUDE.md` apply, in particular:

- **Git.** You are free to commit and push. One line per commit message, short but
  specific about what changed; never a body or description, no trailers, no
  `Co-Authored-By`, no "Generated with", no emoji. Commit only as the configured git
  identity and never add yourself in any form. Never pass `--author`, set
  `GIT_AUTHOR_*` or `GIT_COMMITTER_*`, or touch `git config user.*`. Never
  force-push or rewrite history. Commit only when `just check` passes. Push to
  `origin` on `main`.
- License header on every source file. Dependencies only through `cargo add` /
  `bun add`, and only under licenses `deny.toml` allows.
- Every handler calls `authz::authorize`. Every mutation by a person writes an
  `audit_log` row in the same transaction.
- `rmm` and `remote` never depend on each other.
- Two-factor is asked at sign-in only. Add no other prompt or requirement, also
  not for Uninstall Agent.
- Do not use the names "ConnectWise", "ScreenConnect", "IT Glue" or "Kaseya".
- No new keys are needed from the user. Never read or ask for the private signing
  keys.
- **0.1.0 is released and installed.** Never edit a migration that exists; add
  new ones. Agents of 0.1.x must keep working against the new server until they
  have updated themselves, and the new agent against an old server.
- Keep to what `docs/ARCHITECTURE.md` already holds: no lasting state outside
  PostgreSQL, nothing tied to one machine.
- If a decision here turns out to be wrong for a concrete reason, stop and say so
  instead of working around it.

## 3. Policies & Packages

**Sidebar.** Under Endpoints: Devices, Groups, **Policies & Packages**. The
items Policies and Packages go.

**Page** at `/policies`, title "Policies & Packages", three tabs whose choice is
in the address: Policies (`/policies`), Packages (`/policies/packages`),
Assignments (`/policies/assignments`). `/packages` and `/packages/…` redirect to
their new addresses. A policy's and a package's own page stay as they are,
with breadcrumbs under the new page.

**Policies tab.** One list of every policy, in place of today's tab per kind:

- Columns: Name, Type (Endpoint, Desktop Updates, Server Updates), Description,
  Packages (as today).
- Search by name, and a filter by Type.
- One **Add Policy** button. Its window asks for the Type first, then shows
  that type's fields, as the three forms do today.

**Packages tab.** Today's Packages list, unchanged.

**Assignments tab.** Where a package is given to a site. One row per site:

- Columns: select box, Company, Site, Devices, Package.
- Package is the picker that sits in a company's Sites list today.
- Search by company or site, a filter by company, and "Without a package".
- With sites selected: **Assign Package** gives one package to all of them,
  **Remove Package** takes it from them.
- Archived companies' sites are not listed.

**Company page.** The Package column leaves the Sites list. Nothing on a
company's page assigns a package any more. A site's package is still shown
where a site's details are shown, as text with a link to the package.

Packages are still assigned to sites only. Permissions stay: `policies.manage`.

## 4. Device table views

Applies to every device table: Devices, a company's Agents tab, a group's page.
One set of views per person serves all three.

### 4.1 Arrangement

The row above the table, from the left: search box, filter, **the view tabs**,
and at the right end the **Views** button. The tabs move from the right to the
left, next to search and filter.

- Tabs: General and Patching always, then the person's starred views in the
  order they were starred.
- When the tabs do not fit, they scroll sideways. The scrollbar exists only
  when they overflow and shows only while the pointer is over the tab area.
  The mouse wheel over the tabs scrolls them. The chosen tab is scrolled into
  sight.
- The chosen view is in the address, so a link opens the same view.

**Views button** opens a menu with two headings:

- **Default Views:** General, Patching. Not editable, no star: always tabs.
- **My Views:** each with its name, a star, and an **Edit** button beside it.
  Clicking the star puts the view on the page as a tab or takes it off.
  Clicking the name shows the view once without making it a tab.
- At the bottom: **Add View**.

### 4.2 A view

The window to add or edit one: Name, Description, "Open this view first", and
three tabs.

- **Settings:** row density (Compact, Normal, Comfortable), rows per page (25,
  50, 100), default sort column and order, auto refresh (Off, 30 seconds, 1
  minute, 5 minutes).
- **Columns:** choose and order columns from a searchable list grouped by
  category. Selection box, status and Name are always first and cannot be
  removed.
- **Conditions:** rows of column, operator, value. All must hold. Operators by
  kind of column: text (is, is not, contains, does not contain, starts with, is
  empty, is not empty); number (=, ≠, <, >); date (before, after, in the last N
  hours or days, never); choice (is any of, is none of); yes/no.

Delete is in the edit window. Duplicate makes a copy, also of General or
Patching, which is how someone starts from a default.

### 4.3 Columns that can be chosen

At least these, by category. All sortable and all usable in conditions.

- **Device:** Status, Name, Friendly Name, Remote, Device Type, Operating
  System, OS Version, Last User, Last Restart, Last Seen, Agent Version,
  Enrolled On.
- **Client:** Company, Site, Groups.
- **Hardware:** Manufacturer, Model, Serial Number, Processor, Memory, Storage
  (total), Free Storage, IP Addresses, MAC Addresses.
- **Monitoring:** Open Alerts.
- **Patching:** every column of today's Patching view.
- **Policy:** Package, Endpoint Policy, Update Policy.

On a company's page the Company column is left out, as today.

### 4.4 Server

- Views are stored in PostgreSQL per person: name, description, settings,
  ordered columns, conditions, starred with its order, and which opens first.
  Limits: 50 views a person, 30 columns and 10 conditions a view.
- The device list endpoint takes a view's columns, conditions and sort, and
  filters and sorts **in the database**, never in the browser. A condition
  names a column from a fixed list; nothing a person types becomes SQL.
- A view never widens what a person may see: `authorize` and the person's
  companies apply first, as today.
- A person reads and changes only their own views. Views are **not shared**
  between people in this handoff.
- The list must stay fast: with 10,000 devices any view answers within
  200 ms at the 95th percentile on the load test's database. Measure it and
  add the indexes it needs.

## 5. Search by anything

The search box of the device tables searches far more than the two names, and
suggests while typing.

**Suggestions,** in a dropdown under the box, from two characters on, 200 ms
after the last keystroke. Grouped, at most five a group, the matched part in
bold, groups without a match left out:

| Group | A result shows | Choosing it |
|---|---|---|
| Company | name, number of devices | filters the table to that company |
| Site | name, its company, number of devices | filters to that site |
| Last User | user name, number of devices | filters to that last user |
| Device | name and friendly name | opens the device |
| Serial Number | serial, device name | opens the device |
| IP or MAC Address | address, device name | opens the device |
| Operating System | name and version, number of devices | filters to it |
| Model | manufacturer and model, number of devices | filters to it |

- Under a group with more than five: "View all N matches", which filters the
  table to that group's matches.
- A chosen filter shows as a removable chip beside the search box and is in the
  address.
- Enter without choosing filters the table to devices that match the text in
  any of these fields.
- Arrow keys move through the suggestions, Enter chooses, Esc closes.
- On a company's page only that company's devices are searched and the Company
  group is left out. On a group's page only that group's.
- Placeholder: "Search devices".

**Server.** One endpoint answers the suggestions, with the same authorization
as the list. It answers within 100 ms at the 95th percentile with 10,000
devices; give the searched columns the index that makes "contains" fast, and
measure. The search combines with the view's conditions and the group filter.

## 6. Friendly name

In the Friendly Name column, and wherever the friendly name is shown editable:
the name is plain text, and a pencil appears to its right only while the
pointer is over the cell or the cell has keyboard focus. Clicking the pencil
edits in place, as clicking the name does today. Clicking the name itself no
longer edits. Enter saves, Esc cancels, as today. The pencil must be reachable
with Tab and say "Edit friendly name of …".

## 7. Manage menu and Uninstall Agent

**Removed from Manage:** Add to Group and Remove from Group. A static group's
own page keeps its Add Devices and Remove buttons, which is where membership is
managed from now on.

**Added to Manage:** **Uninstall Agent**, for the selected devices, and the
same action on a device's own page beside Archive. Permission:
`devices.manage`.

What it does: removes Outpost from the device completely, both agents, exactly
as the uninstaller run on the device does today, including giving Windows
Update back as it was, removing a session's printer and stored credentials.

1. A confirmation window names the devices (or their number) and says that
   Outpost will be removed from them and that they then leave the list. No
   second factor.
2. The server writes the order to PostgreSQL and the audit log. The device
   shows **Uninstall pending**.
3. The order goes to `outpost-agent` signed by the command key, like a job,
   signed anew each time it is sent, naming the device and the order's id. The
   agent refuses one that is not signed, not for it, or already carried out.
4. The agent answers that it starts, then starts the installed uninstaller
   detached from itself, silently, so that it survives the agent's own end.
5. On that answer the server archives the device with the reason
   "Uninstalled by <person>" and refuses its agents from then on, as Archive
   does today.
6. A device that is offline keeps its pending order until it connects, however
   long. **Cancel Uninstall** in Manage takes a pending order back.
7. If the uninstaller cannot be started, the agent says why, the order is
   marked failed with that reason, and the device stays as it was.

Works on Windows, macOS and Linux, wherever the uninstaller works today. An
agent of 0.1.x does not know the order: the server waits until the device has
updated itself and sends it then.

If the remote agent is in a session when the order arrives, the session ends
first by R1's rule, with everything it switched on undone.

Tests: a signed order uninstalls on each system CI has; an unsigned or foreign
one is refused; an offline device gets it on connecting; cancel; Windows
Update's settings are back afterwards; no file, service or scheduled entry of
Outpost is left.

## 8. Device page

**Tabs:** Overview, Inventory, Software, Alerts, Patching, Tasks, Remote
Sessions, **Settings** (new, last).

**Overview** becomes two columns.

- **Left, one group titled Device,** a single tall card about a third of the
  width, with these parts under small headings, in this order:
  1. Device: name, friendly name (with the pencil), status, device type,
     operating system, last user, last restart, last seen.
  2. Company, Site and Groups.
  3. Hardware: model, processor, memory, serial number.
  4. Network Addresses: internal IP addresses, MAC addresses.
  5. Storage: each volume with its size and a bar of how full it is.
  6. Outpost Agent and Outpost Remote Agent: version, connected or last seen.
- **Right:** Open Alerts, then all the charts, as they are today.
- On a narrow window the right column goes under the left.
- What is not reported yet shows a dash, not an empty heading.

The four cards Device, "Company, Site and Groups", Outpost Agent and Outpost
Remote Agent of today become that one group. The card "Package and Policies"
leaves the Overview.

**Settings tab:** Package and Policies, exactly what that card shows today,
with links to the package and each policy. Room for more later; nothing else
now.

## 9. Inventory

### 9.1 Layout

Two halves side by side, so that it is not one long list:

- **Left:** System, TPM Details, Graphics Cards, Disks, Volumes, Peripherals.
- **Right:** Network, User Accounts, Shares.

On a narrow window the right half goes under the left. The Software tab stays
as it is.

### 9.2 Sections and fields

| Section | Fields |
|---|---|
| TPM Details (new) | Manufacturer Name, Manufacturer Version, Status, Specification Version |
| Graphics Cards (new) | Name, Resolution, Video Processor, Availability |
| Peripherals (new) | Type, Name, Description |
| User Accounts (new) | Username, Type, Status, Account Lockout |
| Shares (new) | Name, Caption, Type, User Access, Path |
| Network (replaces Network Adapters) | Adapter, IP Address, Subnet, MAC Address, Gateway, DHCP Enabled, DHCP Server, Lease Obtained, Lease Expires |

- TPM Status: Not present, or Present with Enabled / Activated / Owned as they
  are.
- Peripherals: what is attached, such as monitors, printers, keyboards, mice,
  cameras, audio and USB devices. Not the computer's own internal parts.
- User Accounts: the device's **local** accounts only. Type: Administrator,
  Standard or Guest. Status: Enabled or Disabled. Account Lockout: Locked or
  not. Never anything of a password: no hash, age or hint.
- Shares: the folders and printers the device shares, administrative ones
  included. User Access: who may use it and how, in short.
- A section with nothing shows "None". A section the device's agent is too old
  to report shows "Needs a newer agent".

### 9.3 Agent and server

- The agent collects the new parts on **Windows** in full. On macOS and Linux
  it reports what the system has an equivalent for and leaves the rest out; the
  page then shows "Not available on this system" for that section.
- They travel in the inventory the agent already sends, as new fields, and are
  stored with a new migration.
- Lease times change at every renewal. An inventory must not be sent again or
  marked as changed only because a lease was renewed.
- Collecting must not slow a device: the whole inventory stays within the time
  and memory M2 allowed for it; measure before and after.
- Nothing here is a secret, but treat user names and share paths as the
  customer's data: they appear only to people who may see the device.

## 10. Companies table

Two columns after Devices: **Created On** and **Updated On**, sortable, shown
as dates like elsewhere with the exact time on hover. The server already stores
both and the API returns them: no migration. Updated On moves when the
company's own details change (name, logo and the like), as it does today.

## 11. Tests

Beside what each section names: every new page and window in the web tests,
keyboard only where a pointer is not needed; the tabs' overflow and hover
scrollbar in a real browser test; a view's conditions against the database for
every operator; search suggestions for each group and their limits by
authorization; redirects from the old addresses; the measurements of 4.4, 5
and 9.3 written into the report.

## 12. Order of work and commit points

1. Policies & Packages page, sidebar, redirects, company page.
2. Companies columns. Friendly name pencil. Manage menu without the group
   entries.
3. Device page: Overview in two columns, Settings tab.
4. Search by anything.
5. Views: server, then the web UI.
6. Inventory: agent, wire, storage, page.
7. Uninstall Agent: wire, agent, server, web UI.
8. `docs/UI1.md`: this handoff with "What changed while building" and a short
   "Report" with the measurements. `docs/ARCHITECTURE.md` brought up to date.
9. Release by `docs/releasing.md`, so that agents update themselves and start
   reporting the new inventory.

## 13. Acceptance

By the user, on their own instance:

1. The sidebar shows Policies & Packages; its three tabs work; a package is
   assigned to a site on Assignments, also to several at once; the company
   page no longer assigns one.
2. Policies is one list with a Type column, and Add Policy asks for the type.
3. A new view with chosen columns and a condition shows the right devices; its
   star makes it a tab on Devices and on a company's Agents tab; many starred
   views scroll, with the scrollbar only on hover.
4. Typing part of a company, a site, a user, a serial number or an IP address
   in the search suggests it under the right heading.
5. The pencil appears on hover and edits the friendly name.
6. Uninstall Agent removes Outpost from a test device, which leaves the list;
   Windows Update on it is as before Outpost.
7. A device's Overview has the Device column on the left and charts on the
   right; Package and Policies are on Settings.
8. Inventory shows the new sections in two halves for a Windows device.
9. Companies show Created On and Updated On.

## 14. Out of scope

Sharing views between people, shared or integration views. Tickets. The
viewer. The Communicator policy, hypervisors, updates for macOS and Linux,
high availability, code signing.

## 15. Assumptions (flag if wrong)

- Views are private to the person who made them.
- A company's Updated On moves only when its own details change, not when a
  site, contact or device under it does.
- General and Patching are always tabs and cannot be edited; Duplicate is how
  to start from one.
- Choosing a device, serial number or address in the search opens that device;
  the other groups filter the table.
- A package's own page keeps its list of sites as it is today.
- Uninstall Agent archives the device once the agent has said it starts, and
  an offline device keeps the order until it connects.
- The Inventory split of 9.1.
- macOS and Linux agents report only what has an equivalent there.

## 16. What changed while building

- **There is no release yet.** Step 9 waits until the user says so. Until then the entries stay under
  `Unreleased` in `CHANGELOG.md`, and installed agents neither report the new inventory nor know
  the order to uninstall.
- **Companies:** a new or removed logo did not move Updated On before. It does now, as section 10
  says.
- **A device's Overview** leaves out what section 8 does not name: architecture, last address, and when it was
  added, updated and first seen. Clock is shown only when it is wrong, Archived only when it is, with
  the reason if a person did not do it by hand. The first part has no second heading "Device".
- **Free storage** is kept in a table of its own, so that lists can sort by it. A device shows it
  once it has connected to the new server.
- **Search:** `pg_trgm` makes "contains" fast, but the server also runs where it may not be created.
  Text that is confirmed with Enter becomes a chip like any other filter. Several words may each match a
  different field. MAC addresses may be typed with dashes.
- **Conditions:** before and after are about whole days. Memory and storage are compared in GB, and
  are equal if they are so to one digit.
- **Views:** a view that is shown without being a tab is named on the Views button. The default views have
  Duplicate in the menu, because they have no edit window.
- **Inventory:**
  - Network is one panel for each adapter instead of a table of nine columns, which would not fit in half
    a page.
  - Lease times travel beside the hash of the inventory and are not part of it.
  - What Windows counts as inside the computer is no peripheral. Neither are print queues that are programs,
    such as those that write a PDF.
  - Linux tells no DHCP, lockout or resolution, macOS no TPM, status of accounts or lease. Files that
    hold passwords are never read, not even to learn whether an account is locked.
  - A domain controller has no local accounts and shows none.
  - The server asks every device for its whole inventory once after its own update.
  - A section too long for one message is cut.
- **Uninstall Agent:**
  - The agent says that it starts and then waits until the server refuses it, which is the sign that the server
    has archived the device. Only then does it start the uninstaller. A connection that breaks in between
    never removes Outpost from a device that the server still lists: the order comes again.
  - Before it says so, it runs the installed `outpost-setup` once with `--version`. If that does not
    work, the order fails with the reason. Should the uninstaller fail after that, the device is archived
    already and only its own log says why.
  - The server does not look at an agent's version. One that does not know the order ignores it, and gets
    it again when it connects after updating itself.
  - A failed order stays on the device's page with its reason until somebody dismisses it or orders it again.
  - On Linux the uninstaller runs in a unit of its own, because systemd ends whatever a service has
    started.
- **Agents dropped orders they did not expect.** The connection passed on only the messages it had a
  list of. The order to uninstall was not on it, which CI's agents' test found, and neither was
  R1's order to delete stored credentials, which has been so in 0.1.0. Now each message must be named there, or
  the agent does not compile.
- **Two tests that windows of CI's own runners made fail** now and then no longer do: a terminal over the
  desktop, and a dialog box over File Explorer.

## 17. Report

### The device tables

10,000 devices in the development database, which is the PostgreSQL of the load test, with a server that is
not optimized; 95th percentiles.
`just measure-tables` measures them again.

| | Measured | Allowed |
|---|---|---|
| The list, sorted by the slowest column | 108 ms | 200 ms |
| A view with one condition, the slowest | 57 ms | 200 ms |
| A view with ten conditions | 113.5 ms | 200 ms |
| Suggestions for a search, the slowest | 42.2 ms | 100 ms |

### The inventory

On one computer with Windows 11, a release build:

| | Before | Now |
|---|---|---|
| Processor time for all of it | about 7 ms | about 55 ms |
| Memory of the program afterwards | 2.3 MB | 2.4 to 3.1 MB |
| Time from start to end | 17 ms | 5.1 s, of which 5 s waiting for the TPM |

It is collected when the agent connects and every hour, five times in a row here.

Attached devices take about 40 ms, graphics cards about 75 ms, accounts and shares 6 ms. Most of that is
waiting for Windows. Asking for the TPM is refused for whoever is not an administrator, as here, after 5 seconds;
the agent runs as the system account. The whole inventory was 2.4 KB on the wire. The limits of M2, under
1% of a core and under 40 MB, are checked by the agents' test on CI.

### What tests show and what they cannot

- **A view's conditions** are tested against the database with every operator, suggestions for each group and
  with what each person may see, and the tabs' scrolling and scrollbar in a real browser
  (`just browser-test`).
- **Uninstalling** is tested on a runner of each system with real services: the agent is stopped, the
  order given, the agent started again. Then the device is archived and no file, service or scheduled entry is
  left; on Windows, Windows Update has its settings back. That orders which are not signed, for
  another device, for something else or carried out before are refused is tested with the agent's own code,
  without a service.
- **The inventory** is compared with what each system says, on the same runners. They are virtual
  machines, so little is attached to them.

### What only the user can check

Section 13, once there is a release. Of the inventory, above all a computer with a TPM, several monitors
and devices at its USB ports. For Uninstall Agent, a device that is not needed: it is really removed.
