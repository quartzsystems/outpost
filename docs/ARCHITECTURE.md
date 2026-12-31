# Architecture

Outpost is one Rust binary, `outpost`, that serves a JSON API and the web UI, backed
by PostgreSQL. It is installed from a `.deb` or `.rpm` and runs under systemd.

It has two components in one service: the RMM (`rmm`) and remote desktop (`remote`).
Each is a crate with its own routes, mounted by `api`, and each has an agent on every
device. So far devices enroll, connect, report what they are and how they are doing,
run the checks of their policy, run tasks, open terminals, update themselves and, on
Windows, have their system's updates installed and show their screen in a remote desktop
session. Outpost is the sister product of Papyrus, whose foundation it started
from; the two share no code or database.

## Processes and runtime

```
browser ──HTTPS──> reverse proxy ──HTTP──> outpost serve ──> PostgreSQL
                                             │
                                             ├─ /api/v1/*      JSON API (axum)
                                             ├─ /api/openapi.json
                                             ├─ /install/*, /download/*   agents
                                             └─ everything else: embedded SPA

outpost-agent ─────────WSS──> reverse proxy ──> /api/v1/rmm/agent
        └ for each terminal ─> reverse proxy ──> /api/v1/rmm/agent/terminal
outpost-remote-agent ──WSS──> reverse proxy ──> /api/v1/remote/agent
        └ for a session ────> reverse proxy ──> /api/v1/remote/agent/session
outpost-viewer ────────WSS──> reverse proxy ──> /api/v1/remote/viewer
```

- `outpost serve` listens on plain HTTP (`listen`, default `127.0.0.1:8090`). TLS is
  terminated by a reverse proxy in front of it.
- `outpost migrate` applies the embedded migrations. The systemd unit runs it as
  `ExecStartPre`; `serve` refuses to start if the schema does not match the
  binary.
- Logs go to stdout (journald), as text or JSON (`log.format`).

## Crates

Code is grouped by kind under `src/`; each group holds small crates.

| Crate | Role | May depend on |
|---|---|---|
| `core/release` | `VERSION` and build id, read from the root `VERSION` file at build time | nothing |
| `core/model` | Domain types, typed ids (UUIDv7), validation | `release`, `task` |
| `core/task` | What the Script Editor builds: the document, its checks, variables, and the interpreter that runs it. Shared by the server, the agents and the tests | nothing |
| `core/patching` | What an update policy says, when its schedules are due, and how an update stands. Shared by the server, the agents and the tests | nothing |
| `security/authn` | argon2id password hashing, session tokens, CSRF tokens, TOTP, recovery codes | `model` |
| `security/authz` | `authorize(actor, action, resource)` | `model` |
| `security/vault` | Envelope encryption: master key, data keys, seal/open | nothing |
| `security/signing` | Ed25519: device keys, the handshake agents sign, signed commands, signed manifests; bins `agent-keygen` and `agent-manifest` | nothing |
| `protocol/wire` | The Protobuf messages between agents and server, close codes, heartbeat times | nothing |
| `database/db` | Pool, repositories (plain SQL via `sqlx::query!`), migrations, instance keys | `model`, `vault` |
| `server/http` | What `api`, `rmm` and `remote` share: problem+json errors, extractors, the session a handler reads, the client's address, rate limits, the hub of connected agents, and the mailer | `signing`, `wire`, `db`, `model`, `authz`, `vault` |
| `rmm/rmm` | The RMM component: devices, policies, metrics, inventory, alerts and their email, tasks, jobs, schedules, terminals, packages, groups of devices, updates and exclusions | `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `remote/remote` | The remote desktop component: sessions between viewers and devices, their tickets, orders and records, whose credentials are stored where, and the relay between the two | `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `remote/session` | What a session's two ends share: the key exchange and the sealed channel, frames and copied text in parts, the rate, what travels behind the pictures and how much of it, clocks and their comparison | `signing`, `wire` |
| `remote/files` | Files and folders from one end of a session to the other: reading, writing beside the destination, hashes, and going on after a break | `session`, `wire` |
| `server/api` | axum router, handlers, session middleware, OpenAPI | `rmm`, `remote`, `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `server/outpost` | CLI, config, tracing, embedded UI, startup | everything on the server |
| `platform/facts` | What a device is (names, versions, type, last user, last restart), how it is doing (CPU, memory, volumes, network) and what it is made of (hardware, software) | `platform/service`, `signing`, `wire` |
| `platform/guests` | The virtual machines on this device when it is a hypervisor: what Proxmox VE's tools and files or Hyper-V's management service say of them, and a look that costs next to nothing for whether anything changed | `platform/facts`, `platform/service`, `wire` |
| `platform/service` | Services on Windows, macOS and Linux: install, start, stop, remove, look at; programs that end with everything they started; Windows' logon sessions, restarting it, safe mode, keeping it awake, and the printer of a remote session. Calls the systems' own interfaces; like the other `platform/` crates that call them it may use `unsafe` | nothing |
| `platform/pty` | A shell in a pseudo terminal: ConPTY on Windows, a pty on macOS and Linux | `platform/service` |
| `platform/updates` | The operating system's updater behind one interface: what a device needs, downloading, installing, whether a restart is pending; and Windows Update's settings, taken over and given back exactly as they were. Windows for now; a fake one for tests and simulated devices | `core/patching`, `platform/service` |
| `platform/capture` | The displays and the cursor: Desktop Duplication on Windows, GDI where there is none; an X server's screen and windows through shared memory on Linux; and a moving test pattern that carries its number; the cover that blanks a device's screens; and the small windows that ask or tell whoever is there something, drawn by Outpost and the same on every system (`panel`) | `platform/service` |
| `platform/video` | H.264 through the system's codecs, hardware first (Media Foundation on Windows, VA-API on Linux, whose libraries are looked for when it runs); reading it without the system's help (OpenH264, only its decoder, where the feature `openh264` is on: in the viewer for Linux); Outpost's own codec of tiles, which needs nothing of the system; and one that passes pixels on for tests | `platform/capture` |
| `platform/input` | Mouse, keyboard, blocking the device's own, and the clipboard: Windows, X servers (XTest, device grabs, selections), Wayland desktops through their portal, and the clipboard of a Wayland window; and one that only writes down what it was told | `platform/service`, `platform/portal` |
| `platform/sound` | What a device plays, recorded without a driver (WASAPI loopback, or the monitor of a PulseAudio or PipeWire output); playing it; and Opus. A fake one plays a tone nobody hears | nothing |
| `platform/window` | What the viewer's window needs of the system: the keys that the system would keep, pictures shared between two graphics interfaces (Windows), windows to be shown to somebody else, printing a PDF, and opening a folder or an address | `platform/capture`, `platform/portal` |
| `platform/portal` | Asking a Linux desktop's portal for what only it may allow: its screens, mouse, keyboard and clipboard, what it shows to others, keeping it awake | nothing |
| `agent/link` | An agent's connection: enrolling, the handshake, heartbeats, reconnecting, and the queue on disk | `signing`, `wire` |
| `agent/update` | Fetching, verifying and swapping in a new version | `link`, `signing` |
| `agent/agent` | What the two agents share: supervisor, worker, log | `link`, `update`, `platform/*` |
| `agent/monitor` | What `outpost-agent` measures and checks: samples, minutes, live samples, inventory, virtual machines, the policy's checks | `agent`, `platform/*`, `wire` |
| `agent/tasks` | Running tasks on a device: the record of what was started, scripts, output | `agent`, `core/task`, `platform/service`, `signing`, `wire` |
| `agent/patcher` | A device's updates: assessing, downloading, installing and restarting by the policy or when asked, and what is told of it | `agent`, `core/patching`, `platform/facts`, `platform/updates`, `signing`, `wire` |
| `agent/terminals` | Terminals on a device, each on a connection of its own | `agent`, `platform/pty`, `signing`, `wire` |
| `agent/trays` | A tray program on every desktop somebody is signed in to, what it is told and what it says | `agent`, `platform/service`, `wire` |
| `agent/outpost-tray` | The program that shows the icon and its menu, with the person's rights | `platform/service`, `wire` |
| `agent/outpost-agent`, `agent/outpost-remote-agent` | The two agents | `agent`, `monitor`, `tasks`, `patcher`, `terminals`; `capture`, `video`, `input`, `sound`, `session`, `files` |
| `agent/outpost-setup` | The installer, which contains both agents | `agent/*`, `platform/*` |
| `agent/sim` | Simulated devices for the tests and the load test | `core/patching`, `session`, `signing`, `wire` |
| `viewer/client` | A viewer without its window: the link, the connection, the statistics, and a headless one that checks the test pattern | `link`, `session`, `files`, `video`, `signing`, `wire` |
| `viewer/outpost-viewer` | The viewer: window, drawing, toolbar, its place on a computer, updating itself | `client`, `platform/window`, `platform/sound`, `update` |

`core/` and `security/` crates do no network or database I/O and do not depend on
axum or sqlx, so they are unit-tested without a database.

Dependency direction: `outpost -> api -> {rmm, remote} -> http -> db -> {model, authn,
authz, vault}`; anything may use `release`. `rmm` and `remote` never depend on each
other: what both need lives in `core/`, `security/`, `database/` or `server/http`.
Nothing in `core/` or `security/` depends on `db`, `http`, `api` or axum. What runs on
devices and technicians' computers (`agent/`, `platform/`, `viewer/`) never depends on the server's crates, axum or sqlx.
`ci/layers.sh`, part of `just check`, reads `cargo metadata` and fails when one of
these is broken.

`rmm::router()` and `remote::router()` are merged into the protected routes, so the
session middleware runs first and leaves the session in the request for
`http::CurrentSession` to read, as every handler in `api` does.

## Requests

1. The client address is worked out once per request (`client_ip.rs`): the TCP
   peer, or, when the peer is in `trusted_proxies` (default loopback), the
   right-most `X-Forwarded-For` entry that is not itself a trusted proxy.
   `ClientIp` reads it, so the rate limits, sessions, sign-in challenges and
   audit rows all name the real client.
   tower-http layers: tracing, compression, and one (`serve.rs`) that gives every
   response, API and web UI alike, a Content Security Policy (`default-src 'self'`;
   inline styles only, for Mantine; no frames, no plugins), HSTS, `Referrer-Policy:
   no-referrer`, `nosniff`, `X-Frame-Options: DENY` and a `Permissions-Policy`,
   unless the handler set its own; `/api/` responses without a `Cache-Control` get
   `no-store`. Pictures and logos keep `immutable` and their `sandbox` policy; the
   debug-only Swagger page at `/api/docs` has its own policy for its CDN.
2. `/api/v1` routes are split into public (`health`, which answers only
   `{"status": "ok"}`, `ready`, `auth/login`,
   `auth/mfa/verify`) and protected. The protected router is wrapped in the session
   middleware: it reads the session cookie, looks up the session by the SHA-256 of
   its token, rejects with 401 problem+json if absent or expired, and for mutating
   methods requires the `X-CSRF-Token` header to match the session's CSRF token.
   While the instance requires MFA and the session's user has none, it lets through
   only `MFA_ENROLLMENT_ROUTES` (`session.rs`) and answers everything else with
   `403 mfa_enrollment_required`. The same query that loads the session reads that
   setting. Before that, a user who must replace a temporary password gets only
   `PASSWORD_CHANGE_ROUTES` and `403 password_change_required` for the rest.
3. The handler builds an `authz::Actor` from the session and calls
   `authz::authorize(actor, action, resource)` before doing anything else.
   A company the actor cannot access does not exist for them: every route
   that names one goes through `companies::authorize_in`, which answers
   `404 No such company` for it (by id or short id alike) and keeps `403`
   for one they see but may not act on.
   `GET /users` and `GET /groups` leave out of `company_ids` the
   companies the actor cannot access, and an update keeps those it was not
   shown. Nobody gives a role with a permission they lack, or changes, deletes or
   resets the password or second factor of a user who has one: the user routes
   check `Action::RoleAssign` against the role's permission set
   (`Resource::Permissions`, a custom role's loaded by `users::authorize_role`),
   for the role given and for the target's current one. Administrators have
   every permission, so this never stops them.
4. Mutations run in a transaction that also inserts the `audit_log` row.
5. Errors are RFC 9457 `application/problem+json` with a stable `code`.

Every route is registered through `utoipa-axum`, so the OpenAPI document
(`outpost openapi`, `/api/openapi.json`) always lists every route. The web client's
types (`src/web/app/src/api/schema.d.ts`) are generated from it.

## Data

- Primary keys are UUIDv7 generated in the application.
- `created_at`/`updated_at` on every table, `archived_at` instead of deletes.
- Tenant-owned tables carry `company_id uuid not null` with an index.
- `audit_log` is append-only (a trigger rejects `UPDATE` and `DELETE`).
- Session tokens are stored only as SHA-256 hashes; passwords as argon2id PHC strings.
- The session cookie is `__Host-outpost_session`: the prefix makes the browser
  refuse it unless it is `Secure`, `Path=/` and without `Domain`, so no other
  host under the same domain can set or shadow it. The MFA cookie's narrower
  `Path` allows only `__Secure-`.

- Tables a component owns are prefixed `rmm_` (`rmm_devices`,
  `rmm_enrollment_tokens`) or `remote_` (`remote_sessions`). Shared tables
  have no prefix.

The migrations group the tables by subject: `0001_shared` (functions), `0002_users_and_roles`,
`0003_signing_in`, `0004_companies`, `0005_groups_and_access`, `0006_audit_log`,
`0007_instance` (instance keys and settings), `0008_devices` (enrollment tokens and
devices), `0009_monitoring` (policies, packages, metrics, inventory and alerts),
`0010_command_keys`, `0011_patching` (how a device stands with its updates),
`0012_device_groups`, `0013_tasks` (tasks, jobs and their runs, schedules and
terminal sessions) and `0014_updates` (updates, exclusions and installs), whose counting
`0015_update_counts` replaces. `0016_companies` drops what companies no longer have:
types, statuses, favorites, visits, quick notes and sidebars. `0017` to `0020` are remote
sessions. `0021_device_storage`, `0022_device_search`, `0023_device_views`,
`0024_device_sections` (more of the inventory) and `0025_uninstalls` belong to the tables
and pages of devices. `0026_remote_desktops` keeps whether a device's screen can be shown,
and `0027_hypervisors` what runs on hypervisors.

## Devices and their agents

**Enrolling.** An enrollment token belongs to one site of one company, runs out after
a time or a number of uses, and is stored only as its SHA-256. `outpost-setup` makes an
Ed25519 key on the device and sends the public half with the token, a hash that
identifies the machine and its facts to `POST /api/v1/rmm/enroll`. The token is not
used again; the private key never leaves the device (`device.toml`, readable by root
or administrators only). The same machine enrolling again into the same company
keeps its device row and gets the new key.

**Connecting.** Each agent opens a WebSocket to its component's `/agent` route. The
server sends 32 random bytes; the agent signs them together with the device id, its
role and the server's host name, so an answer is good once, for one role, on one
server. Every message is one Protobuf message in a binary frame. Both sides send
something at least every 10 seconds and give the other up after 25 seconds of silence.
Agents reconnect with exponential backoff from 1 second to 5 minutes, with full
jitter; a revoked device tries once an hour.

**Who is online** is known only in memory, in the hub (`http::agents`). A disconnect
writes "last seen", and so does once a minute while connected; heartbeats never touch
the database. The hub also publishes what changed; `GET /api/v1/rmm/events` sends each
user the changes of the devices they may see. The stream starts with `reset`, and sends
it again after losing anything; the web UI then reloads its lists. It closes the stream
while its tab is in the background.

**On the device** each service is a supervisor that starts the agent proper as its
child, the worker, and starts it again if it dies.

**Updating.** The server's welcome names the version it serves. An agent that runs
another waits a random part of 10 minutes, fetches `manifest.json`, `manifest.sig` and
its own binary, and checks the signature against the key compiled into it, then size
and SHA-256. It refuses an older version. The supervisor starts the new binary from
where it was downloaded; only once that has completed a handshake does it take the old
one's place. If it has not within 2 minutes, the old one goes on and reports it,
which writes `device.update_rolled_back`. A manifest that does not verify is reported
as `device.update_refused`. A version that failed is tried again after 6 hours.

**Uninstalling.** An order to remove Outpost waits in `rmm_uninstalls`, one for a device at
most, and is sent, signed anew, when it is given and whenever the device connects. An agent
that does not know it ignores it, and gets it again after updating itself. The agent checks
that its `outpost-setup` runs and answers that it starts; the server archives the device in
the transaction that ends the order, and closes its connections. Only that refusal makes the
agent start the uninstaller, detached, and note the order as carried out. So neither side is
left with a device that the other has given up.

**Which agents a server has.** The packages carry the binaries and the signed
manifest in `/usr/share/outpost/agents`, always of the server's own version: a release
build does not start with others. See `docs/releasing.md` for the key.

## Tables of devices

One list (`db/device_list.rs`) serves the devices, those of a company and those of a group. It
filters, sorts and pages in the database. A column is one of `model::DeviceColumn`, which
decides the SQL; whatever a person types is a bound parameter. What the person may see comes
first, and nothing else widens it.

**Searching.** `GET /rmm/device-search` suggests companies, sites, users, devices, addresses,
systems and models, at most five of each with their number. Choosing one narrows the list
down by the same fields. Trigram indexes serve "contains" where `pg_trgm` can be created;
without it the search works and is slower.

**Views.** A person's own columns, conditions and settings are in `rmm_device_views` and
nobody else reads them. The list is given a view's id and takes the conditions from the
database. General and Patching are part of the web UI (`devices/views.ts`), not rows. Which view
is shown, and what was searched for, is in the address.

## Monitoring

**Policies and packages.** A policy is of one kind: Endpoint (the checks, and the
switches for remote access, scripts and terminals), Desktop Updates, Server Updates or
Communicator (what the person at the device sees of Outpost). A
package has a slot for each kind. A site has exactly one package, its own or the
instance's default, and a device takes its policies from there and from nowhere else:
the Endpoint policy, or the default one if the slot is empty, and the update policy for
what it is, desktop or server (which a hypervisor is, too), or none (the view `rmm_device_policies`). Every edit of
any policy takes the next number of one sequence, so a version alone names a policy in
one state. The server sends each agent its policies after the welcome and whenever they
change; the agent keeps them on disk and answers with the version it runs.

**Communicator policies** hold names of the device, its site and its company, so a device
gets not the policy but what it is to show (`wire::Communicator`), with everything filled
in. `rmm/communicator.rs` gathers changes for a moment, works this out for the devices they
concern and tells those for whom it is different from last time; every five minutes it looks
at all of them. An uploaded icon is drawn by the server into a PNG of 64 by 64 pixels
(`rmm/icons.rs`, `rmm_policy_icons`), which fits into one message and leaves nothing of
the file that somebody uploaded.

**The icon in the tray** is shown by `outpost-tray`, a program of its own with the rights of the
person who is signed in. `outpost-agent` has it inside, so that one signature and one update are
for both, puts it beside itself and has one run on every desktop somebody is signed in to
(`agent/trays`). It writes what to show to the program's input and reads from its output
whether the icon is there; the program ends when its input does. It holds no key, has no
connection and can do nothing but show, open the policy's `https://` addresses and ask for
the end of a remote session. The agent keeps what the server said last on disk, so the
icon is there without a connection, too. On Linux the agent's sandbox keeps it from
starting anything as somebody else: systemd runs one `outpost-tray all` in a unit of its
own, which starts one for each person and passes on what it is told. The desktop draws the
icon and the menu itself there, from what it is told on its bus (StatusNotifierItem); one
without a tray is reported as `CommunicatorState`, which a device's page shows. Who is
connected comes from the remote desktop helper through a channel in the logon session
(`service::meeting`), not through either agent's connection.

**Measuring.** `outpost-agent` samples every 5 seconds and keeps two minutes in memory.
Each minute becomes one record in a queue on disk (`agent/link/queue.rs`), which leaves
it only when the server has acknowledged it. The queue is an append-only file with a
checksum on every entry; a torn end is cut off. It holds seven days. After reconnecting
a backlog waits up to 15 seconds and goes out 60 minutes at a time with a pause between
messages, oldest first.

**Storing.** The server gathers minutes of all devices for up to a second and writes them
in one statement, together with how far it now has each queue (`rmm_device_queues`), and
acknowledges after the commit. A number it already has is acknowledged and not stored
again. `rmm_metric_samples` has a partition for each day; a job makes tomorrow's and
drops those past the retention. Up to 24 hours are shown by the minute, longer ranges as
hourly averages. A device whose clock is more than 30 seconds off has its times corrected
by the difference measured at the handshake.

**Live.** `POST /devices/{id}/watch` holds for 30 seconds, and an open page repeats it.
While anybody watches, the server has the agent send its samples, passes them to the
event streams of the sessions that watch, and stores none.

**Inventory.** The agent sends a hash of it when connecting and every hour, and the
inventory itself only if the server asks for it because it has another one. Lease times
change by themselves, so they are sent beside the hash and are not part of it. A section
that the system has no equivalent for is named as such; one the server never got is from an
agent that is too old.

**Virtual machines.** A device is a hypervisor when its agent says so: Proxmox VE is
installed, or it is Windows Server with the Hyper-V role. The agent asks what runs them,
locally: `pvesh`, `qm` and the files of Proxmox' cluster file system, or Hyper-V's management
service. It takes a look every 30 seconds that needs no program to be started (files that are
in memory, or one question to that service), and makes the whole list only when that shows a
change, and every hour. The list goes to the server on every connection and whenever it is
made. The server stores it as a whole (`rmm_guests`), with nothing in it of where disks are,
snapshots, notes or passwords.

**Which device a virtual machine is** the server works out. Every agent reports its system's
UUID with the hardware, but for one in a container, which would see its host's. A guest is the
device with the same UUID, in either byte order, or else the only device with one of its
hardware addresses. Devices that share a UUID are copies of each other, and none of them is
anything until that is put right. A device is one guest at most: where several could be it, the
one that runs, and then the one that came last. Database triggers note in `rmm_guest_work` that
hardware, a list or an archived device changed, and a task works all of it out again within a
second (`db::guests::rematch`). Whoever may see a hypervisor sees all its guests' names, but a
link only to devices they may see; whoever may not see the hypervisor is not told its name.

**Checks** run in the agent on its own samples, so they need no connection; only Offline
runs in the server, every 10 seconds, from "last seen" and the hub. An alert opens once a
check has failed for its time and closes after it has passed for 2 minutes. Alert events
have a queue of their own on the device. At most one alert is open for a device, check
and volume, which a unique index makes sure of.

**Email.** Opening an alert marks it as due in the same transaction. One task sends what
is due, keeps to 20 in 10 minutes over restarts too (`rmm_alert_emails`), and never holds
up an alert.

## Tasks

**Signed commands.** TLS may end at a proxy, so a device does nothing merely because it
arrived over its connection. The server has an Ed25519 command key (`command_keys`,
its private half sealed). A device gets the public half when it enrolls and keeps it in
`device.toml`; one enrolled before there was a key takes the first it is sent. Every job
and every terminal ticket is signed over its purpose, the device, the run or session, an
expiry of five minutes and a hash of exactly what is to run (`signing::Command`). It is
signed anew each time it is sent. The agent refuses and reports
(`device.command_refused`) what is not signed, has expired or is meant for another
device. A new command key is itself signed with the one before.

**A task** is a script or, from the Script Editor, a document of rows. Every save is a new
version. The document is typed all the way: `core/task` defines it, checks it when it is
saved, and interprets it on the device. Its interpreter asks a `Host` to run scripts,
print and wait, so its tests need no device. Values reach a script as environment
variables `OUTPOST_NAME` and are never put into its text.

**Jobs and runs.** A job is one request to run one version on some devices, a run is that
on one device. Both are committed before anything is sent, and no transaction is open
while devices are contacted. One task, the courier (`rmm/deliver.rs`), sends jobs, at
most 100 every 50 ms. It sends a run again after 30 seconds, or when the device
connects, until the device says that it holds it, and ends what has expired.

**Once.** The device appends the run's id to its record (`tasks/`, in its state
directory), and flushes it to the disk, before it starts anything. An id on record is
never started again; the agent answers with what became of it. A run that was going on
when the agent or the machine stopped is reported as failed, "interrupted". What becomes
of a run, and what it prints, goes through a third queue on disk (see Monitoring), so it
arrives once, too.

**Ending.** A script and everything it started end together (`service::contained`): in a
job object on Windows, a process group on macOS, and on Linux in a transient systemd
unit of its own, which also puts it outside of the agent's sandbox.

**Output.** The device keeps the first and the last 512 KB of a run. While a page shows a
run, the browser says so every few seconds, and the agent also sends what is printed
within 50 ms; each piece says at which byte it begins, so what comes twice or late does
no harm. The agent replaces the values of secret parameters with `***` before anything
leaves the device or is written to its queue.

**Secrets.** The values of secret parameters are sealed with the `commands` instance key
and deleted when the job or the scheduled task that holds them ends.

**Schedules.** `rmm_scheduled_tasks.next_at` says when an entry is due. One task sleeps
until the earliest, claims it with `for update skip locked`, starts its job and sets the
next time in one transaction. After the server was down each fires once. Local times are
kept across daylight saving changes with the time zones compiled in.

## Terminals

`POST /devices/{id}/terminal` creates a session, sends the device a signed ticket and
answers with an address that is good once, for 30 seconds. The agent opens a connection of
its own for the session, proves who it is and presents the ticket; the browser connects to
the address. One task for each session (`rmm/terminals.rs`) joins the two and passes on
bytes as they come.

Every hop is bounded. The browser says how much it has drawn; more than 256 KB beyond that
is not read from the device, whose agent then does not read from the shell. What is typed
goes the other way on its own and is held back in the browser until the device has taken
it, so Ctrl+C gets through while output waits. The last 64 KB shown are kept: a browser
that lost its connection comes back within 30 seconds and goes on at the byte it has.

A session ends on Disconnect, when the shell exits, 30 seconds after the browser is gone,
after 30 minutes without input, when the user is signed out or loses the right, when the
policy turns Terminal off, or with the device's connection. The shell and all it started
end with it. `rmm_terminal_sessions` says who had one, not what was typed.

## Remote desktop

From Windows and Linux to Windows and Linux. macOS is built and tested on both ends, and switched off in
releases.

**Starting.** `POST /remote/devices/{id}/sessions` checks the right, the company, the
policy's Remote Access, that the remote agent is online and that nobody else has a session
there. It answers with an `outpost://` link that holds a ticket, good once and for 60
seconds, of which only the hash is kept. Windows opens the viewer with the link; the viewer
connects, presents the ticket and its key. The server then sends the device a **session
order** over its standing connection, signed as every command is. The agent checks it,
opens a connection of its own for the session and proves who it is. From then on one task
for each session (`remote/relay.rs`) passes frames on, a bounded number at a time: a viewer
that reads slowly slows the device down and costs the server nothing.

**Ending.** By the viewer, the server going away, a side that does not come back within 30
seconds, or at the server's next look, which it takes every 5 seconds and whenever something
changes: the user has lost the right, the policy turned Remote Access off,
the device was archived, or somebody ended it. Signing out of the web UI does not end it. `remote_sessions` keeps who, from where, when,
why it ended, how many bytes, and how the screen was captured and encoded; not what was seen
or typed. A side that comes back in time goes on with new keys and a whole picture.

**What the encryption gives, and what not.** Viewer and agent each make an X25519 key for
every session. The viewer's half travels in the signed order, the agent's half back signed
with the device's own key, whose public half the server gives the viewer. HKDF-SHA-256 makes
from the exchange one key for each direction and each time the two are joined, and every
message is sealed with ChaCha20-Poly1305, numbered by a counter; one that does not open ends
the session. The cryptography is `x25519-dalek`'s and RustCrypto's. So a reverse proxy that ends TLS, whoever records what
passes behind it, and the relay's own memory have only ciphertext, and neither can change,
repeat or leave out a message unnoticed. A recording cannot be opened later either, as the
keys are gone with the session. It does **not** protect from a server that has been taken
over: the server introduces the two sides, so it could give the viewer another device's key,
and send the device an order with a key of its own. Nor does it hide when a session takes
place, between whom, and how much is sent.

**On the device** the service has no screen. For a session it starts a helper, the same
program, in the Windows session that owns the console, as SYSTEM, so that it can show the
sign-in screen, the lock screen and elevation prompts. The helper captures, encodes and
types, and talks to the service through pipes only. It moves when the console changes hands
or the viewer chooses another logon session, and ends with the session. Without a session
there is none. Windows draws nothing for a logon session that nobody sees, so a disconnected
one is given the device's own console for as long as it is shown, which is refused while
somebody uses that. The service notes which one it is and leaves it after a crash too.

**On Linux** systemd's login manager says which sessions there are and which one people see
(`service::logins`), the login screen's among them. The helper runs in that session as whoever it
belongs to, without any right of root: its environment, account and groups are read off a
program that already runs there. It captures through the X server's shared memory, looks only when
something was drawn, and types with its extension for tests. The service's unit is hardened so
that it could reach neither a desktop nor anybody's files, and an update of the agent does not
change installed units. So the supervisor stays in it, and has systemd start its worker in a unit of its
own, `outpost-remote-agent-worker`, that ends with the service at the latest. That worker is root with
its rights, as the service is the system account on Windows; it takes orders only as signed ones.
Files it writes are given to the owner of the folder they are in, through the folder that was
opened and not its name again. Credentials are sealed with a key that lies beside them for root
only: Linux has nothing that every device could keep it in.

What a helper of Linux switched on ends with its connection to the X server: the devices it
holds, the screens it keeps lit, the clipboard. Keys do not, so the next helper first lets go of
what is still held by the server's devices for programs.

**On macOS** only launchd can start something in a desktop that may see it, so the order is turned
round: a LaunchAgent for the session types `Aqua` and `LoginWindow` keeps `outpost-remote-agent helper wait`
running in each. It comes to the service's socket, `/var/run/outpost-remote-agent.sock`, says what can be done
there (`RemoteDesktop`, as the server gets it), and starts a helper when the service sends a ticket for one.
The service lets in only its own program, by the path of the process at the other end, and a helper only as
the account whose desktop it is for. The desktop in front is that of whoever owns `/dev/console`. What
somebody allows in System Settings counts only for processes that begin after it, so what is allowed is asked of a new
one each time, every five seconds as long as something is missing. The service writes the LaunchAgent itself
when it starts, since agents update without their installer. Credentials are sealed with a key from the system's
keychain. The agent still starts on macOS 12.0, without ScreenCaptureKit, which it is therefore linked to weakly.
Where the pixels of several displays are is `capture::Place`: macOS counts in points, each display with a scale of its
own. Whatever a helper switched on macOS takes back when its process is gone: the dark screens are the process's own
gamma tables, and `caffeinate` watches it. `release::MACOS_SESSIONS` is the switch for all of it, see
[releasing.md](releasing.md#macos).

A **Wayland** desktop shows and takes nothing unless its portal has asked somebody there
(`portal::Desktop`), and there is no way around that. The helper asks when a viewer wants to
see something, and says so with `NoPicture`, which takes the picture's place in the viewer; after a
minute, or a no, the session is over. What is to be remembered is a token of the desktop's. The helper
gives it to the service (`RestoreToken`, which goes no further), as the account's own programs
should not find it, and the service hands it to the next helper of that account. An answer that
allows only looking is not kept. Pictures come through PipeWire (`capture::Cast`), mouse and keys go to
the portal, each after the one before is done, because it works on several at once. Characters
are typed by the names that the desktop's keymap has for them: it would drop others silently.

The agent is static, so that one file runs on every Linux, and a static program cannot load a
library. PipeWire is one, and so is a graphics adapter's. So the agent contains itself a second
time, built for the C library of desktops (`ci/agents.sh`, glibc 2.28 or later), puts that beside
itself as `outpost-remote-desktop` and starts helpers with it. Where it does not run, helpers are the
agent itself, which is enough for X11.

**What a device can do.** Only the device knows, so it says so in one list,
`remote::Abilities`: for everything a viewer can ask for (`remote::Can`) nothing, or a
sentence with why not. The service answers for what it does itself (`stage::SERVICES`), the
helper for the rest (`kit::HELPERS`), as that depends on the desktop it is in. Inside a
session the list goes to the viewer, which shows what is not possible disabled with that
sentence and never asks which system it talks to. Outside one the agent tells the server
whether its screen can be shown, or why not, together with the list, whenever that changes.
That is all the server learns of it; `remote_desktops` keeps it for the **Remote** menu and the
device's page, and `POST /remote/devices/{id}/sessions` refuses with the same reason. Agents
from before this say nothing: one on Windows is ready, any other is not.

**Whoever is at the device** is asked and told as the device's Communicator policy says. `remote`
reads that policy through `db` and puts its part on sessions into the signed order
(`SessionOrder.at_device`), so neither a viewer nor the relay can leave the question out. The service
decides (`consent.rs`), and the helper only shows and passes on what was pressed (`at_device.rs`,
`capture::panel`). Until somebody has allowed it, the service passes nothing on in either direction but
the time and `NoPicture`, which the viewer shows as it does for a Wayland desktop. What a viewer asks for
meanwhile is dropped, except for what it wants to see, which begins afterwards. The windows take no
keys, so nobody answers with what they were just typing, and no press in the first 400 ms counts.
Whether somebody is signed in and the screen is locked is looked at when the session begins. The logon
session of somebody else is theirs to allow: choosing it asks there, and a no leads back to the one
before. A restart that the session asked for is not a new question; the service notes on disk that this
session was allowed. The banner belongs to the helper: another one shows it again after a crash, and
while the screens are covered it stays below the cover. The helper also tells the tray who is connected
(`service::meeting`). An agent that can do this lists `Can::AskPermission`; the server starts no session
with one that does not while the policy asks, and answers `needs_newer_agent`. The answer, its time, who
was signed in and whether they ended the session are in `remote_sessions`.

**Displays.** Each display is a stream of its own, with its own capture, encoder and
decoder, and only those that a window shows exist. They share the line: equal parts of its
rate, and turns where there is not room for all. While the viewer's list of monitors is
open, the others send a small picture now and then. The device looks at its displays every
250 ms; one that changed begins anew and the others go on.

**Switches.** What is switched on in the viewer (Block Guest Input, Blank Guest Monitor,
Acquire Wake Lock, Share Clipboard) is something the helper holds, and that Windows takes back
when the process is gone: a blocked input, a window, a request for power. So no way of
ending leaves any of it behind, a killed helper included. The device says how each switch
is, and the viewer shows that and not the click. The service remembers what is wished for
the next helper, and tells the server what was used, which `remote_session_events` keeps:
what and when, never what was copied or typed. Of files it keeps the path on the device, the
size and the hash, of printing the number of pages. A transfer that is over is in the audit
log as well, whatever ended it.

Blocking is held twice, since `BlockInput` alone is said to let some laptops' touchpads through: beside it
the helper has a keyboard hook and a mouse hook that drop whatever does not carry the
technician's mark. Whether the block still holds is found out without touching it: ten times a
second another thread of the helper moves the mouse by a pixel. While Windows blocks, no hook sees
that; once one does, it drops it, and the block was lifted, by Ctrl+Alt+Del at the device. The
helper then gives up its hooks as well and says so.

**What travels behind the pictures.** Files, copied pictures, screenshots and printed pages
share the sealed channel with the screen and may not make it wait. Pictures, input and sound
go first. The rest is sent only while there is nothing else to send, and only so much is on
its way at a time that it hardly waits anywhere: whoever takes it says how much has come,
and as soon as that takes longer than the quickest lately, less is sent (`session::bulk`).
Its kinds take turns by weight, so a screenshot does not wait for a file. None of it is
stored on the server or can be read there.

**Files** are read and written by the service, as the system account. Each is written beside
its destination under a temporary name and put in its place when all of it has come and its
SHA-256 is the one the sender worked out. The side that writes notes on its
disk where a file may be there in part and which large one was last, so a transfer goes on
after a lost connection or a restart of the device. What is there in part is removed when the
transfer or the session is over, and what a crash left when the agent starts.

Files that are dropped onto the picture go where they are dropped. The viewer first asks what
is at that pixel, and the helper answers with a folder or with nothing: it asks File Explorer
itself, through the interfaces of its windows, and has every path worked out there, since the
helper belongs to the system, whose desktop is another one. Which item of a list is pointed at is known to UI
Automation by name and place, and has to agree with what Explorer says of it. Whatever is not certain counts as
nowhere, as does no answer within a second, and the viewer then asks for the folder. Only the
folder's path travels, inside the session, and the service writes the files as it does all others.

**Credentials** a technician stores are sealed by Windows' data protection for the machine,
bound to the technician's id, in a folder that only the system account may read. The signed
order says whose session it is, so another technician's session does not see them. Nothing
can ask for them back: the one thing that uses them is Send To Screen, which looks for the
fields of a sign-in screen or elevation prompt and types each where it belongs. The server
knows only who has some on which device (`remote_credentials`). From the web UI it orders a
device to forget them, signed like every order (`Purpose::ForgetCredentials`); one that is
offline is told when it connects.

**Printing.** Outpost has no driver. While Activate Remote Printing is on there is a printer
that uses Windows' own PDF driver and writes to one file, in a folder that only the system
account may read. The agent takes each finished file away, sends it and keeps it until the
viewer says that it has it. The printer is the one thing in a session that Windows would keep
after a crash, so the service has it and not the helper, and removes it when the session
ends, when the agent starts and when it is uninstalled.

**Sound** is what the default output plays, recorded in the helper as it is played, in Opus
packets of 20 ms. It is dropped before a picture has to wait for it. **Share My Desktop** is
the session's picture turned around: the viewer captures a monitor or a window, without its
own windows, and encodes; the helper decodes and draws it in a window that takes no input
for the technician's computer.

**Restarting.** The viewer asks the server, which looks at the user's rights, writes the audit
log and signs an order for one restart of this device in this session. The device notes on
its disk that the order was used, sets safe mode if that is wanted, says that it goes and
restarts. The session stays open for up to 10 minutes. When the agent is back it is called
again; it has a new key for the session, signed with the device's own as the first one was,
and the count of epochs goes on, so no key is ever used twice. **Safe mode** is a boot
setting and two registry entries that let the agents start there. A note on the disk is
written before either, and the remote agent takes them back as the first thing it does,
whatever mode it started in: the restart after that is always a normal one.

**A picture's way.** Desktop Duplication hands over the screen as a texture when it has
changed; the adapter turns it into NV12 and encodes it, without the picture passing through
main memory. Where an adapter cannot, the next one is tried, and Microsoft's software
encoder last. Where there is no H.264, as on Windows Server without Media Foundation, or
where the viewer has none, Outpost's own codec takes its place: the picture is cut into
tiles, only those that changed are sent, and each is kept exactly if it is text or lines and
made coarser if it is not. The session's record says which side lacks H.264. The frame is cut into parts of 32 KB, sealed and sent. The viewer decodes it on
its adapter and draws that texture. A picture that stands still is sent a few times more,
sharper each time, and then nothing is sent. The cursor travels by itself.

On Linux pictures pass through main memory, from the X server or PipeWire to the adapter, which
encodes them through VA-API. There is no encoder of the processor's there: Outpost's own codec takes
its place. Drivers differ in what they write themselves, so the sequence's parameters are always
written anew, with the colors and with the promise that no picture is held back, and each picture's
number is checked: one a driver has lost is encoded again as one that stands alone. The viewer
decodes on the adapter as well, and with OpenH264 where it cannot.

**Rate.** The viewer says when it has a frame; one that took longer than the quickest lately
has waited somewhere. When frames wait the helper lowers quality, then frames per second,
and while too much is on its way it encodes nothing: the next picture is what the screen
shows then. When they do not, it goes back up. At most 60
frames a second and 30 Mbit/s, and less if the viewer chose a lower quality.

**The viewer** is one file. Started by itself it stores itself for this user and registers
the scheme; no administrator is needed. If the server is newer it fetches that viewer,
verified as agents verify theirs, before it uses the ticket. It says what it runs on, so
that it is only told of one for its own system. On Linux there are also packages (`.deb`,
`.rpm`), which put it in `/usr/bin`; that one does not replace itself but says where the
newer package is. On a Mac it is a signed bundle in a disk image, and a newer one takes the place of all of
it. The server lists what it has in the answer that starts a session, and
serves it under `/download/viewer/`.

Nothing above `platform/` asks which system it is on. Keys are the one difference that
shows: on Windows a hook has all of them before Windows does (`window::Keyboard`), elsewhere
they come to the window as to any program's (`KEYS_COME_TO_WINDOWS`) and `Keyboard` only
takes those the desktop would keep. On X11 that is a grab of the keyboard while the window is
in front; on Wayland the compositor is asked not to act on its shortcuts, and may refuse. Then the
viewer says so once and Essentials sends them. Either way a key travels by its place, as scan
code set 1 has it (`keys.rs`).

`--headless` holds a session
without a window and checks every picture of the test pattern; `--record` writes when each
was captured, encoded, sent, decoded and shown. `just measure-remote` does both ends on one
computer.

## Groups of devices

A group is static, holding what a person put in it, or dynamic, holding what matches its
rules, and its scope is a site, a company or all of them. Not to be confused with
`groups`, which are of users.

Who is in which is stored (`rmm_group_members`), so using a group works nothing out. The
rules are a typed document, checked when it is saved and turned into a query whose values
are bound parameters. Triggers note each device that changed in a way rules may look at in
`rmm_group_work`, in the transaction that changed it; one task in `rmm/groups.rs` takes
them from there, works out those devices only and announces what changed. Once a day it
goes over the rules that depend on the date. Groups that look at each other are worked out
in order, and never lead back to themselves.

## Patching

Windows only. Agents of other systems say that it is not available and touch nothing.

**Who decides.** The server sends the update policy and the device's excluded KBs. The
agent (`agent/patcher`) works from what it last received and its own clock, so a device
that is offline during a span still installs. `core/patching` says what is due and what
status an update has, for both sides. The "next" times on a device's page are the ones the
agent worked out.

**Windows' own settings.** While automation is on, Outpost sets up to four values of the
Windows Update policy in the registry. Before the first of them changes, what each was, or
that there was none, is written to a record on disk, which later changes never overwrite.
Giving back sets each to what the record says, removes the keys that were not there,
restarts the Windows Update service and deletes the record last, so that it can be
interrupted and run again. The agent does it when automation ends, whatever ended it, and
`outpost-setup uninstall` does it from the record with no agent and no server. A value
that something else, such as a domain, changes meanwhile is left alone and named on the
device's page.

**Assessing.** Once a day, at a time that follows from the device's id, after installs and
restarts, and when asked. The agent sends a hash of what it found; the server asks for the
list only if it has another one, and of at most 32 devices at a time, since 2,000 that
connect at once would otherwise keep each other waiting. `rmm_updates` has each distinct
update once, `rmm_device_updates` how it stands on each device. Triggers keep the totals
for each company, update and device, and no page counts rows.

**Installing.** Updates are installed one at a time, and before each one the agent asks
again whether it may: the span may have ended, a person may have called it off, an
exclusion may have come. The install is on the disk before it starts. If the agent or the
machine stops, nothing is started again blindly: the next assessment says what became of
each. A task and an install never run at the same time. Results have a queue of their own
on the device (see Monitoring), so each is in `rmm_update_installs` once, for a year.

**By hand.** Run Assessment, Install Updates Now, installing chosen updates and Restart
are jobs like those of tasks: signed, sent until the device has them, done once.

**Exclusions** name KBs and the companies, sites, groups and devices they apply to. A
device's KBs are the sum of all that apply. Triggers note in
`rmm_update_work` whom a change concerns, and `rmm/patching.rs` sends those their policy
anew.

## Signing in

1. `POST /auth/login` checks the password (argon2id, in `spawn_blocking`). A user
   without a second factor gets a session at once: `200`, `SessionInfo` and the
   `__Host-outpost_session` cookie. A failure writes `auth.login_failed` with the
   address only when it parses as one, else `{ "email": null, "malformed": true }`,
   so a password typed into the wrong field is never stored. An `email` over 254
   bytes or a `password` over `authn::MAX_PASSWORD_BYTES` is refused at once,
   with no lookup and no hashing.
2. A user with a confirmed TOTP authenticator gets `202` and an `MfaChallenge`
   instead, and a `__Secure-outpost_mfa` cookie (`SameSite=Strict`, sent only to
   `/api/v1/auth/mfa`, five minutes). Its token's SHA-256 is a `login_challenges`
   row, not a session: nothing behind the session middleware accepts it.
3. `POST /auth/mfa/verify` takes a six-digit code or a recovery code. A right one
   deletes the challenge and starts the session through the same function the
   password-only path uses. A TOTP step is accepted only if it is newer than the
   user's `last_used_step`, in one `UPDATE`, so a code cannot be replayed.
4. Wrong codes count against the challenge (five end it), against the user (ten in
   a row lock code entry for 15 minutes, in `user_totp`) and in the in-memory login
   rate limiter like wrong passwords.
5. The rate limiter (`rate_limit.rs`) counts every password or code attempt when
   it starts, under the same lock as the check, before any hashing, so attempts
   sent at once cannot all pass; a right one is given back. Per 15 minutes it
   allows 30 attempts per client address, 5 per address and account together, and
   50 per account from all addresses, so nobody locks a known user out from one
   address. Every argon2id run in `api` goes through `hashing.rs`: a semaphore
   with one slot per core, waited on for at most two seconds, then `503 busy` with
   `Retry-After: 1`.

The `security` row of `settings` holds `require_mfa` and the password policy. With
`require_mfa` on, a user without a second factor signs in with the password and
gets `mfa_enrollment_required: true`; the web app's sign-in card then walks them
through enrollment (`/me/mfa/totp/enroll`, `/me/mfa/totp/confirm`) before anything
else.

A password someone else set is temporary: the one a user is created with, and
one an administrator or user manager sets (`POST /users/{id}/password`, or
`outpost admin reset-password`). `users.password_change_required` is set with it
and `password_expires_at` seven days on; after that the login answers
`invalid_credentials` as for a wrong password. Until the user chooses their own
(`POST /me/password`), `require_session` lets through only `GET /me`,
`POST /me/password`, `GET /password-policy` and `POST /auth/logout`, and every
other route is `403 password_change_required`. This gate runs before the MFA one,
so a new user on an instance that requires two-factor authentication first
chooses a password, then sets up the authenticator. Changing one's own password
needs the current one, and a code when two-factor authentication is on; it ends
every other session of the user. Setting one for someone else ends all of theirs.

A session lasts 12 hours from signing in (`expires_at`) and ends sooner when it is
unused for the instance's idle timeout (`idle_timeout_minutes` in the `security`
settings, 5 to 720, default 30). `sessions.last_seen_at` is checked in the same
query that loads the session, and `require_session` moves it forward at most once
a minute, so a busy session costs one write a minute. `GET /me/sessions` lists a
user's live sessions; `DELETE /me/sessions/{id}` ends another one of their own
(`auth.session_revoked`), and is 404 for anyone else's and 409 for the one making
the request.

## Secrets

`vault` implements envelope encryption: the master key (32 random bytes, base64, in
`master_key_file`) wraps data keys; values are sealed with XChaCha20-Poly1305 under a
data key, with the owning row id as associated data.

- `outpost keys` (`keys_cmd.rs`, `db::rotation`) replaces the master key or an
  instance key, rewriting what it protected in one
  transaction and reopening it all with the new key before committing.
- Secrets are sealed with **instance keys**, one per purpose, in `instance_keys`,
  wrapped with `outpost:instance-key:<purpose>` as associated data.
  `serve` loads (or on first start creates) the `auth` key with
  `db::instance_keys::load_or_create` and keeps it in `AppState`; the master key is
  dropped after that. A master key that does not unwrap a stored key stops
  startup with a message saying the key file does not match the database.
- The SMTP password in the `email` settings is sealed with the `auth` key too, with
  `settings:email:password` as associated data. The API never returns it.
- Users' TOTP secrets are in `user_totp.secret_sealed`, sealed with the `auth` key
  and the user id as associated data. Recovery codes are stored only as SHA-256 of
  their normalized form, login challenge tokens only as SHA-256. No secret, code or
  `otpauth` URI is written to the audit log, traces or `Debug` output.

## Build and delivery

1. `bun` builds `src/web/app` into `src/web/app/dist`.
2. `cargo build --release --target x86_64-unknown-linux-musl` embeds `dist` with
   `rust-embed` and links a fully static binary. Debug builds do not embed: they
   proxy UI requests to the Vite dev server.
3. `ci/agents.sh` builds the agents and `outpost-setup` on a runner of each system
   (static musl on Linux, static runtime on Windows, one universal file on macOS), the
   viewer on Windows and Linux, and signs their manifest. The viewer for Linux needs a
   desktop's libraries, which it opens when it runs; it is linked with zig for glibc 2.28, so
   that it starts on systems older than the runner.
4. `ci/package.sh` wraps the server, the agents and the viewer into a `.deb` (cargo-deb) and an `.rpm`
   (cargo-generate-rpm), versioned from `VERSION`, and writes `SHA256SUMS`.
5. `install.sh` fetches the newest package, verifies its checksum, and hands it to
   `apt-get`/`dnf`. Package scripts own all install and upgrade behaviour.

`just browser-test` opens pages of the web UI in an installed Chrome or Edge, for what jsdom
does not lay out: scrolling and hovering.

`ci/agent-test.sh` installs, updates, breaks, rolls back and removes real services, by hand and by the
server's order, on a runner of each system, compares their inventory with what the system says, and fills a
volume with and without a connection. `ci/load-test.sh` has 2,000 simulated agents work
for ten minutes against the packaged server, stay away for five and return, and then
compares every stored row with what was measured. `ci/load-test.sh BIN tasks` runs a task
on 2,000 while they stay, while 500 of them leave at different moments and while the
server is killed, compares every run with what its device did, and has 50 terminals show
1 MB each. `ci/load-test.sh BIN updates` has 2,000 devices report 460 updates each and
install what they need while some leave and some restart, and compares every install and
every count. `ci/load-test.sh BIN remote` holds 50 remote desktop sessions, 20 of
them with two displays, each display with 5 Mbit/s, for five minutes beside 2,000 working agents, and compares every frame. The agents' test also runs a task of each kind, a schedule and a terminal; on
Windows it compares the settings of Windows Update before and after each way in which
Outpost gives them back, and has a real assessment. It installs no updates and restarts
nothing: that is tested against a fake updater.
