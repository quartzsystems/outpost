#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Builds and signs what the server offers to devices.
#
#   ci/agents.sh build DIR [--version X.Y.Z]
#       Builds both agents and outpost-setup, which contains them, for the
#       system this runs on, into DIR under the names the manifest uses:
#       Linux x86_64 (needs musl-tools), Windows x86_64 (from Git Bash) or
#       macOS, for both of its architectures in one file. On Windows also
#       the viewer, outpost-viewer, which technicians download.
#   ci/agents.sh sign DIR [--version X.Y.Z]
#       Writes manifest.json and manifest.sig for the files in DIR with the
#       private key in AGENT_SIGNING_KEY, and checks them with the public one.
#
# Agents trust the key in src/packaging/agent-signing-key.pub, or the one in
# OUTPOST_AGENT_PUBLIC_KEY if that is set: for tests, with a throwaway key.
# --version is for tests, too: the same commit as another version.

set -euo pipefail

# Git Bash rewrites values that look like paths for the Windows programs it
# starts, and one key in 64 begins with a slash.
export MSYS2_ENV_CONV_EXCL="AGENT_SIGNING_KEY;OUTPOST_AGENT_PUBLIC_KEY"

cd "$(dirname "$0")/.."

PROGRAMS=(outpost-agent outpost-remote-agent outpost-setup)
KEY_FILE=src/packaging/agent-signing-key.pub

die() {
  echo "agents.sh: $*" >&2
  exit 1
}

# Builds everything for target $1 into directory $2, the agents first.
build_target() {
  local target="$1" out="$2" suffix="" program
  case "$target" in *windows*) suffix=.exe ;; esac
  local built="${CARGO_TARGET_DIR:-target}/$target/release"
  cargo build --release --locked --target "$target" -p outpost-agent -p outpost-remote-agent
  local agents
  agents="$(cd "$built" && pwd)"
  # Windows' own form of the path, for the compiler.
  if command -v cygpath >/dev/null; then agents="$(cygpath -m "$agents")"; fi
  OUTPOST_SETUP_AGENTS="$agents" cargo build --release --locked --target "$target" -p outpost-setup
  mkdir -p "$out"
  for program in "${PROGRAMS[@]}"; do
    cp "$built/$program$suffix" "$out/$program$suffix"
  done
}

build() {
  local dir="$1" program stage
  [ -n "${OUTPOST_AGENT_PUBLIC_KEY:-}" ] || [ -s "$KEY_FILE" ] ||
    die "there is no $KEY_FILE, and OUTPOST_AGENT_PUBLIC_KEY is not set"
  stage="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$stage'" EXIT
  mkdir -p "$dir"
  case "$(uname -s)" in
    Linux)
      build_target x86_64-unknown-linux-musl "$stage"
      for program in "${PROGRAMS[@]}"; do
        cp "$stage/$program" "$dir/$program-linux-x86_64"
      done
      ;;
    MINGW* | MSYS*)
      # No device should need the Visual C++ runtime installed first.
      export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static"
      build_target x86_64-pc-windows-msvc "$stage"
      for program in "${PROGRAMS[@]}"; do
        cp "$stage/$program.exe" "$dir/$program-windows-x86_64.exe"
      done
      cargo build --release --locked --target x86_64-pc-windows-msvc -p outpost-viewer
      cp "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-msvc/release/outpost-viewer.exe" \
        "$dir/outpost-viewer-windows-x86_64.exe"
      ;;
    Darwin)
      export MACOSX_DEPLOYMENT_TARGET=12.0
      build_target aarch64-apple-darwin "$stage/arm"
      build_target x86_64-apple-darwin "$stage/intel"
      # An installer contains the agents of its own architecture.
      for program in "${PROGRAMS[@]}"; do
        lipo -create -output "$dir/$program-macos-universal" \
          "$stage/arm/$program" "$stage/intel/$program"
      done
      ;;
    *) die "there are no agents for $(uname -s)" ;;
  esac
  ls -l "$dir"
}

sign() {
  local dir="$1" version="$2" key="$KEY_FILE"
  [ -n "${AGENT_SIGNING_KEY:-}" ] || die "AGENT_SIGNING_KEY is not set"
  cargo run -q --locked -p signing --bin agent-manifest -- sign "$dir" "$version"
  if [ -n "${OUTPOST_AGENT_PUBLIC_KEY:-}" ]; then
    key="$dir/.key"
    printf '%s\n' "$OUTPOST_AGENT_PUBLIC_KEY" > "$key"
  fi
  # The private key must be the other half of what the agents trust.
  (unset AGENT_SIGNING_KEY; cargo run -q --locked -p signing --bin agent-manifest -- verify "$dir" "$key")
  rm -f "$dir/.key"
}

main() {
  local command="${1:-}" dir="${2:-}" version
  [ -n "$dir" ] || die "usage: agents.sh build|sign DIR [--version X.Y.Z]"
  version="$(ci/version.sh)"
  if [ "${3:-}" = --version ]; then
    [[ "${4:-}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "--version must be MAJOR.MINOR.PATCH"
    version="$4"
    export OUTPOST_VERSION_OVERRIDE="$version"
  elif [ "$#" -gt 2 ]; then
    die "unknown argument '$3'"
  fi
  case "$command" in
    build) build "$dir" ;;
    sign) sign "$dir" "$version" ;;
    *) die "unknown command '$command'" ;;
  esac
}

main "$@"
