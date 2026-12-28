# Architecture

Outpost is one Rust binary, `outpost`, that serves a JSON API and the web UI, backed
by PostgreSQL. It is installed from a `.deb` or `.rpm` and runs under systemd.

It has two components in one service: the RMM (`rmm`) and remote desktop (`remote`).
Each is a crate with its own routes, mounted by `api`. So far each has only a status
route; agents, monitoring and remote sessions come in later milestones (`docs/M0.md`,
section 11). Outpost is the sister product of Papyrus, whose foundation it started
from; the two share no code or database.

## Processes and runtime

```
browser ──HTTPS──> reverse proxy ──HTTP──> outpost serve ──> PostgreSQL
                                             │
                                             ├─ /api/v1/*      JSON API (axum)
                                             ├─ /api/openapi.json
                                             └─ everything else: embedded SPA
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
| `core/model` | Domain types, typed ids (UUIDv7), validation | `release` |
| `security/authn` | argon2id password hashing, session tokens, CSRF tokens, TOTP, recovery codes | `model` |
| `security/authz` | `authorize(actor, action, resource)` | `model` |
| `security/vault` | Envelope encryption: master key, data keys, seal/open | nothing |
| `database/db` | Pool, repositories (plain SQL via `sqlx::query!`), migrations, instance keys | `model`, `vault` |
| `server/http` | What `api`, `rmm` and `remote` share: problem+json errors, extractors, the session a handler reads, the client's address, rate limits | `db`, `model`, `authz` |
| `rmm/rmm` | The RMM component: devices, monitoring, policies, scripts and patching, as they are built | `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `remote/remote` | The remote desktop component: sessions between viewers and devices, as they are built | `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `server/api` | axum router, handlers, session middleware, OpenAPI | `rmm`, `remote`, `http`, `db`, `model`, `authn`, `authz`, `vault`, `release` |
| `server/outpost` | CLI, config, tracing, embedded UI, startup | everything |

`core/` and `security/` crates do no network or database I/O and do not depend on
axum or sqlx, so they are unit-tested without a database.

Dependency direction: `outpost -> api -> {rmm, remote} -> http -> db -> {model, authn,
authz, vault}`; anything may use `release`. `rmm` and `remote` never depend on each
other: what both need lives in `core/`, `security/`, `database/` or `server/http`.
Nothing in `core/` or `security/` depends on `db`, `http`, `api` or axum.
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

- Tables a component owns are prefixed `rmm_` or `remote_` (none yet). Shared tables
  have no prefix.

The migrations group the tables by subject: `0001_shared` (functions), `0002_users_and_roles`,
`0003_signing_in`, `0004_companies`, `0005_groups_and_access`, `0006_audit_log`,
`0007_instance` (instance keys and settings) and `0008_devices` (enrollment tokens and
devices).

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
3. `ci/package.sh` wraps the binary into a `.deb` (cargo-deb) and an `.rpm`
   (cargo-generate-rpm), versioned from `VERSION`, and writes `SHA256SUMS`.
4. `install.sh` fetches the newest package, verifies its checksum, and hands it to
   `apt-get`/`dnf`. Package scripts own all install and upgrade behaviour.
