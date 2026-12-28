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
check: fmt-check clippy deny test check-headers check-version shellcheck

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

shellcheck:
    shellcheck ci/*.sh
