# Outpost

Self-hosted RMM (remote monitoring and management) platform with built-in remote
desktop: one instance, many client companies. Single static binary (Rust, axum,
PostgreSQL) with the web UI (React, Vite) embedded, shipped as `.deb` and `.rpm`.
`docs/M0.md` is the founding handoff, `docs/M1.md` to `docs/M5.md`, `docs/R0.md` to
`docs/R2A.md`, `docs/R3.md` and `docs/UI1.md` the ones after it;
`docs/ARCHITECTURE.md` describes how the pieces fit.

Do not use the names "ConnectWise", "ScreenConnect", "IT Glue" or "Kaseya", their
logos or their UI assets anywhere in code, docs or UI.

## Rules

- **Git.** One short line per commit message: no body, no trailers, no
  `Co-Authored-By`, no "Generated with", no emoji. Commit only as the configured git
  identity; never pass `--author`, set `GIT_AUTHOR_*`/`GIT_COMMITTER_*` or touch
  `git config user.*`. Push to `origin`; never force-push or rewrite history.
  Commit only when `just check` passes.
- **License header** on every source file (`.rs .ts .tsx .js .css .sql .sh .toml .yml`,
  `justfile`, systemd units, package scripts), after any shebang, followed by a blank
  line. Exempt: JSON, lockfiles, `.sqlx/`, `.html`, Markdown, `LICENSE`.
  `just check-headers` enforces it.
- **Dependencies** are added with `cargo add` / `bun add`, never by typing a version.
  Lockfiles are checked in. One deliberate exception: `jsdom` is held at `^26`, the
  last major without `undici`, because newer ones fail on the bun runtime the tests
  run on (`bun --bun vitest run`) and need a newer Node than build hosts have.
- No `unwrap()`/`expect()` outside tests and startup. Clippy runs with `-D warnings`.
- No ORM. SQL lives in `src/database/migrations/*.sql` and `sqlx::query!` macros.
  After changing a query run `just prepare` and commit `.sqlx/`.
- **Version** lives only in `VERSION`. Crates stay at `0.1.0`, `package.json` at
  `0.0.0`; never bump them. Releases: see `docs/releasing.md`.
- Every handler calls `authz::authorize`; never inline permission checks.
  Every mutation writes an `audit_log` row in the same transaction.
- `src/web/app/src/api/schema.d.ts` is generated (`just gen-api`); never edit it.
- **Agents.** What runs on devices is in `src/agent` and `src/platform` and never
  depends on the server's crates; neither does the viewer in `src/viewer`. `unsafe` is
  allowed only in `platform/service`, `platform/pty`, `platform/updates`, `platform/capture`,
  `platform/video`, `platform/input`, `platform/sound` and `platform/window`, each block with a `SAFETY` comment. A device does nothing the server
  has not signed (`signing::Command`), and starts a run once at most. Never generate, read or ask for the agent signing key's
  private half; tests make throwaway keys.
- **Components.** RMM code goes in `src/rmm`, remote desktop code in `src/remote`.
  The two never depend on each other; what both need lives in `core/`, `security/` or
  `database/`. Tables a component owns are prefixed `rmm_` or `remote_`; shared
  tables have no prefix. `ci/layers.sh` checks the dependencies.
- What gets installed on a device is an **update**, never a "patch", in the UI, the API and
  the docs. Patching is the feature. Tests never change Windows Update's settings, install
  an update or restart anything on a developer's machine: they use the fake updater, and
  `ci/agent-test.sh` is for CI's runners only. Nor do they take the mouse, the keyboard or the
  clipboard, set safe mode or add a printer: `OUTPOST_TEST_INPUT`, `OUTPOST_TEST_SAFE_MODE` and
  `OUTPOST_TEST_PRINTER` are for CI.
- A session leaves nothing behind on a device: whatever the viewer can switch on there is held by
  the helper process, so that Windows takes it back when that ends, and is tested so. The
  one exception is the printer, which Windows keeps: the service has it, and takes it away when the
  session ends, when the agent starts and when it is removed.
- Web UI: Mantine for components, forms and hooks, Tabler icons,
  TanStack Router (file routes) and TanStack Query over the generated
  `openapi-fetch` client; `@xterm/xterm` for the terminal. No Tailwind, Sass, CSS-in-JS runtime, other component
  library or global state library. Style with Mantine props and theme, CSS modules
  where needed; no hex colors or pixel font sizes in components. The theme lives
  only in `src/web/app/src/theme.ts`. Nothing is loaded from another origin.
- Navigation is the left sidebar only. The main one (`layout/MainSidebar.tsx`) has
  exactly seven items, in this order: Dashboard, Clients, Endpoints, Alerts,
  Automations, Patching, Settings. Clients, Endpoints, Automations, Patching and Settings
  are dropdowns that hold pages; the others are single links until they have pages to hold. The
  pages under `/settings` are listed beside them (`layout/SettingsLayout.tsx`,
  `admin/pages.ts`), not in the sidebar. A company is a page with the tabs Info,
  Sites and Agents, under the same sidebar. The companies list is a plain table, without
  recents or favorites. The header bar has no tabs; do not add any.
- Brand assets are the Quartz-supplied Outpost logo files: the favicon in
  `src/web/app/public/`, logo and mark SVGs in `src/web/app/src/assets/`, shown
  through `components/Logo.tsx`. Use them as supplied; do not redraw or recolor.
- `src/web/app/src/routeTree.gen.ts` is generated by the router's Vite plugin
  (on `vite`, `vite build` and the tests); never edit it.

## Layout

```
src/core/model       domain types, ids, validation (no I/O)
src/core/task        the Script Editor's document, its checks and its interpreter, for
                     the server and the agents
src/core/patching    what an update policy says, when it is due and how an update stands, for
                     the server and the agents
src/core/release     VERSION and build id, read at build time
src/security/authn   argon2id, session and CSRF tokens, TOTP, recovery codes
src/security/authz   authorize(actor, action, resource)
src/security/vault   envelope encryption (master key, seal/open)
src/security/signing Ed25519: device keys, the handshake, signed commands and manifests;
                     bins agent-keygen and agent-manifest
src/protocol/wire    Protobuf messages between agents and the server (proto/)
src/database/db      pool, repositories, migration runner
src/database/migrations  NNNN_name.sql, forward-only
src/platform/facts   what a device is, how it is doing and what it is made of: facts,
                     measuring, inventory
src/platform/guests  the virtual machines on a hypervisor, asked of Proxmox VE or Hyper-V
src/platform/service services on Windows, macOS and Linux; programs that end with all
                     they started; logon sessions, Ctrl+Alt+Del, restarting, safe mode; accounts, shares and
                     attached devices; the desktops of Linux' logon sessions and of a Mac
src/platform/pty     pseudo terminals
src/platform/updates the operating system's updater behind one interface: Windows Update, and a fake
                     one; taking over its settings and giving them back
src/platform/capture the displays, the cursor and the cover that blanks them; the small windows that ask
                     or tell whoever is at a device; also a moving test pattern
src/platform/video   H.264 through the system's codecs; Outpost's own codec, for where there
                     is none; also one that passes pixels on
src/platform/input   mouse, keyboard, blocking them, the clipboard; also one that only writes
                     down
src/platform/sound   what a device plays, playing it, and Opus; also one that plays a tone to
                     nobody
src/platform/window  what the viewer needs of the system: the keys it would keep, shared pictures,
                     windows to share, printing, opening folders and addresses
src/platform/portal  asking a Linux desktop's portal for what only it may allow: a Wayland desktop's screens,
                     mouse, keyboard and clipboard
src/agent/link       an agent's connection: enroll, handshake, reconnect, the durable queue
src/agent/update     signed updates: fetch, verify, swap
src/agent/agent      what both agents share: supervisor, worker, log
src/agent/monitor    what outpost-agent measures, reports and checks
src/agent/tasks      running tasks, once each
src/agent/patcher    a device's updates: assessing, installing and restarting by the policy
                     or when asked
src/agent/terminals  terminals on a device
src/agent/trays       a tray program on every desktop somebody is signed in to
src/agent/outpost-tray  what shows the icon in the tray, with the person's rights; outpost-agent
                     has it inside
src/agent/outpost-agent, outpost-remote-agent   the two agents
src/agent/outpost-setup  the installer, with both agents inside
src/agent/sim        simulated devices; bins tls-proxy, load-test and terminal
src/remote/session   what a session's two ends share: the sealed channel, frames, rate, clocks,
                     what travels behind the pictures
src/remote/files     files and folders from one end of a session to the other
src/viewer/client    a viewer without its window: link, connection, statistics, headless
src/viewer/outpost-viewer  the viewer: window, drawing, toolbar, updating itself
src/server/http      what api, rmm and remote share: Problem errors, extractors,
                     the session a handler reads, client address, rate limits,
                     the mailer
src/rmm/rmm          the RMM component: its routes under /api/v1/rmm
src/remote/remote    the remote desktop component: its routes under /api/v1/remote
src/server/api       axum routes, middleware, OpenAPI; e2e tests in tests/
src/server/outpost   the binary: config, CLI, tracing, embedded UI
src/web/app          Vite + React + TypeScript; browser/ has the tests in a real browser
src/packaging        systemd unit, sysusers, example config, package scripts;
                     viewer/ has the viewer's desktop entry and what makes it a bundle on macOS, agents/ has the agents' units, plists and install scripts
ci/                  version.sh, headers.sh, layers.sh, package.sh, install-test.sh,
                     agents.sh, apple.sh, agent-test.sh, load-test.sh, test-postgres.sh, desktop.sh
```

Dependency direction: `outpost -> api -> {rmm, remote} -> http -> db -> {model, authn,
authz, vault}`; anything may use `release`; `signing` and `wire` depend on nothing of
ours and serve both the server and the agents. Nothing in `core/` or `security/` depends
on `db`, `http`, `api` or axum.

## Commands

Needs: Rust (pinned by `rust-toolchain.toml`), `just`, `bun`, Docker,
`shellcheck`, `cargo-deny`, `cargo-nextest`, `sqlx-cli` (`cargo install sqlx-cli --no-default-features
--features postgres,rustls`). On Windows, recipes run under Git for Windows' bash
(`C:/Program Files/Git/bin/bash.exe`); packaging and the static build need Linux
(CI, or Docker).

```
just db-up          start dev PostgreSQL (compose.dev.yml)
just dev            PostgreSQL + server (:8090) + Vite (:5174)
just check          everything CI checks; run before every commit
just fmt            format Rust
just test           Rust tests with cargo-nextest, then doc tests (needs just db-up)
just prepare        refresh the .sqlx/ offline query cache
just gen-api        regenerate src/web/app/src/api/schema.d.ts
just web-test       web app tests in watch mode
just browser-test   the few web tests that need a real browser (Chrome or Edge)
just build          web build + static musl binary (Linux)
just package        .deb, .rpm and SHA256SUMS into dist/ (Linux)
just package-next   the same build as the next patch version, into dist-next/
just install-test IMAGE   install/update test in a container
just load-test      2,000 simulated agents against a release build, about 20 minutes;
                    `just load-test tasks` for tasks and terminals, about 2;
                    `just load-test updates` for updates, about 5;
                    `just load-test remote` for remote desktop sessions, about 7
just measure-tables the tables of devices and their search with 10,000 devices, a minute
just measure-remote this Windows computer's screen in the viewer, and how long each stage took
just measure-files  how fast files go in a session, and what that does to the pictures
```

`DATABASE_URL` defaults to the dev database,
`postgres://outpost:outpost@127.0.0.1:15433/outpost`. The dev port is 15433
(`OUTPOST_DEV_DB_PORT`) so it does not clash with a local PostgreSQL on 5432.
Use `127.0.0.1`, not `localhost`: the container listens on IPv4 only, and on
Windows every connection to `localhost` first waits about two seconds on `::1`.
Query macros compile offline from `.sqlx/` (`SQLX_OFFLINE=true` in
`.cargo/config.toml`); `just check-sqlx` fails if that cache is stale.
