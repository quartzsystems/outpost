# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

set shell := ["bash", "-euo", "pipefail", "-c"]
set windows-shell := ["C:/Program Files/Git/bin/bash.exe", "-euo", "pipefail", "-c"]

export DATABASE_URL := env("DATABASE_URL", "postgres://outpost:outpost@127.0.0.1:" + env("OUTPOST_DEV_DB_PORT", "15433") + "/outpost")
export OUTPOST_DATABASE_URL := env("OUTPOST_DATABASE_URL", DATABASE_URL)

# List recipes.
default:
    @just --list

# Everything CI checks. Must pass before every commit.
check: fmt-check clippy deny check-sqlx test web-check check-headers check-version check-layers shellcheck check-api

# Format all Rust code.
fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

deny:
    cargo deny check

# Run all Rust tests (integration tests need DATABASE_URL; see `just db-up`):
# cargo-nextest runs every test binary at once, then cargo the doc tests,
# which nextest does not run.
test:
    cargo nextest run --workspace --no-tests=pass
    cargo test --workspace --doc

check-headers:
    ci/headers.sh

check-version:
    ci/version.sh check

# Fail if a crate depends on one its layer must not reach.
check-layers:
    ci/layers.sh

shellcheck:
    shellcheck install.sh uninstall.sh ci/*.sh
    shellcheck -s sh src/packaging/agents/unix.sh src/packaging/scripts/package-hooks.sh src/packaging/scripts/deb/* src/packaging/scripts/rpm/*.sh

# Start the development PostgreSQL.
db-up:
    docker compose -f compose.dev.yml up -d --wait

# Stop the development PostgreSQL (data is kept in a volume).
db-down:
    docker compose -f compose.dev.yml down

# Apply migrations to DATABASE_URL.
migrate:
    cargo run -q -p outpost -- migrate

# Refresh the .sqlx/ offline query cache from the dev database.
prepare:
    sqlx migrate run --source src/database/migrations
    cargo sqlx prepare --workspace -- --all-targets

# Fail if the .sqlx/ cache does not match the queries (migrates DATABASE_URL first).
check-sqlx:
    sqlx migrate run --source src/database/migrations
    cargo sqlx prepare --workspace --check -- --all-targets

# Install the web app's dependencies from bun.lock.
web-install:
    cd src/web/app && bun install --frozen-lockfile

# Test, type-check and lint the web app. The tests run first: Vite's router
# plugin regenerates src/routeTree.gen.ts on the way.
web-check: web-install
    cd src/web/app && bun run test
    cd src/web/app && bun run typecheck
    cd src/web/app && bun run lint

# Run the web app's tests in watch mode.
web-test:
    cd src/web/app && bun x vitest

# What only a real browser can tell, in the Chrome or Edge that is installed.
browser-test: web-install
    cd src/web/app && bun run test:browser

# Build the web app into src/web/app/dist.
web-build: web-install
    cd src/web/app && bun run build

# Static release binary with the web UI embedded (Linux, needs musl-tools).
build: web-build
    cargo build --release --locked --target x86_64-unknown-linux-musl -p outpost
    @echo "built target/x86_64-unknown-linux-musl/release/outpost"

# .deb, .rpm and SHA256SUMS into dist/ (Linux; see ci/package.sh). They carry
# agents and the viewer for Linux only, signed by a throwaway key; for the viewer
# that needs zig and cargo-zigbuild.
package:
    ci/package.sh --local-agents

# The same build packaged as the next patch version into dist-next/, for the
# update test (Linux).
package-next:
    ci/package.sh --local-agents --out dist-next --version "$(ci/version.sh | awk -F. '{ print $1 "." $2 "." $3 + 1 }')"

# Install, re-run and update test in a container, e.g. `just install-test debian:12`.
# Needs dist/ and dist-next/ (just package package-next).
install-test image:
    ci/install-test.sh {{image}} dist dist-next

# 2,000 simulated agents against a release build of the server: ten minutes of
# work, five and a half away, and their return. Or `just load-test tasks`: tasks
# and terminals, about two minutes; or `just load-test updates`: updates, about
# four; or `just load-test remote`: remote desktop sessions beside the agents,
# about seven. In a database of its own.
load-test *arguments: db-up
    sqlx database drop -y --database-url "$(sed 's|/[^/]*$|/outpost_load|' <<< "$DATABASE_URL")"
    sqlx database create --database-url "$(sed 's|/[^/]*$|/outpost_load|' <<< "$DATABASE_URL")"
    mkdir -p src/web/app/dist
    cargo build --release --locked -p outpost -p sim
    DATABASE_URL="$(sed 's|/[^/]*$|/outpost_load|' <<< "$DATABASE_URL")" ci/load-test.sh "${CARGO_TARGET_DIR:-target}/release" {{arguments}}

# How long the table of devices and its search take with 10,000 devices, about
# a minute.
measure-tables: db-up
    cargo nextest run --locked -p api --test device_table --run-ignored only --no-capture

# Shows this computer (Windows) in the viewer, through a server and a device of
# its own, and says how long every stage took once the window is closed. More
# for the viewer, such as `--seconds 60 --software` or `--pattern 2560x1440`;
# see `outpost-viewer --help`. Input is not acted on.
measure-remote *options: db-up
    cargo build --profile measure --locked -p outpost-viewer
    mkdir -p .dev
    OUTPOST_VIEWER="$(cygpath -w "$PWD/${CARGO_TARGET_DIR:-target}/measure/outpost-viewer.exe")" \
      OUTPOST_VIEWER_OPTIONS="--record $(cygpath -w "$PWD/.dev/measured.csv") {{options}}" \
      cargo nextest run --cargo-profile measure --locked -p api --test remote_whole --run-ignored only --test-threads 1 --no-capture measure

# How fast files go in a session, and what that does to the pictures;
# OUTPOST_MEASURE_MB and OUTPOST_MEASURE_FILES say how much.
measure-files: db-up
    cargo nextest run --cargo-profile measure --locked -p api --test remote_files --run-ignored only --no-capture measure_files

# Development: PostgreSQL, the server on :8090 and Vite on :5174 (hot reload).
# Open http://localhost:5174; /api is proxied to the server.
dev: db-up web-install
    mkdir -p .dev
    test -f .dev/master.key || (head -c 32 /dev/urandom | base64 > .dev/master.key && chmod 600 .dev/master.key)
    cargo run -q -p outpost -- migrate
    trap 'kill 0' EXIT INT TERM; OUTPOST_MASTER_KEY_FILE=.dev/master.key OUTPOST_DATA_DIR=.dev cargo run -p outpost -- serve & (cd src/web/app && bun run dev) & wait

# Print the generated TypeScript API schema, with license header.
_api-schema:
    @printf '%s\n' "// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is" "// licensed under the terms of the MIT license which can be found in the" "// root directory of this project." ""
    @cargo run -q -p outpost -- openapi | (cd src/web/app && bun x --bun openapi-typescript)

# Regenerate src/web/app/src/api/schema.d.ts from `outpost openapi`.
gen-api:
    just _api-schema > src/web/app/src/api/schema.d.ts

# Fail if the checked-in schema.d.ts differs from `outpost openapi`.
check-api:
    just _api-schema | diff -u src/web/app/src/api/schema.d.ts - && echo "schema.d.ts is current"
