#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Builds the release packages. The only thing that does; CI and `just package`
# both call it. Needs Linux x86_64 with musl-tools, bun, cargo-deb and
# cargo-generate-rpm.
#
#   ci/package.sh (--agents DIR | --local-agents) [--out DIR] [--skip-build] [--version X.Y.Z]
#
# Writes into DIR (default dist/):
#   outpost_<version>_amd64.deb
#   outpost-<version>-1.x86_64.rpm
#   install.sh
#   uninstall.sh
#   SHA256SUMS      checksums of all of the above
#
# It fails if the release signing key inline in install.sh or uninstall.sh
# differs from src/packaging/release-signing-key.asc. The release workflow
# signs SHA256SUMS (SHA256SUMS.asc) after this; see docs/releasing.md.
#
# --agents names a directory from `ci/agents.sh sign` with the agents and
# installers for every system and the viewer; the packages carry it. --local-agents makes one
# with Linux agents only, signed by a throwaway key: enough to try a package
# on this machine, not to publish it.
#
# The version comes from ci/version.sh. --version is for the install/update
# test only: it rebuilds this commit as if VERSION said X.Y.Z.

set -euo pipefail

cd "$(dirname "$0")/.."

TARGET=x86_64-unknown-linux-musl
# Where the package metadata in src/server/outpost/Cargo.toml finds them.
AGENTS=target/package-agents
RELEASE_KEY=src/packaging/release-signing-key.asc

die() {
  echo "package.sh: $*" >&2
  exit 1
}

# Fails unless the key block inline in script $1 is exactly $RELEASE_KEY.
check_inline_key() {
  local script="$1"
  sed -n '/^-----BEGIN PGP PUBLIC KEY BLOCK-----$/,/^-----END PGP PUBLIC KEY BLOCK-----$/p' "$script" |
    cmp -s - "$RELEASE_KEY" ||
    die "the release key inline in $script differs from $RELEASE_KEY"
}

# Builds Linux agents of version $1 into $AGENTS, signed by a key nobody keeps.
local_agents() {
  local dir
  dir="$(mktemp -d)"
  OUTPOST_AGENT_PUBLIC_KEY="$(cargo run -q --locked -p signing --bin agent-keygen -- "$dir/key")"
  export OUTPOST_AGENT_PUBLIC_KEY
  ci/agents.sh build "$AGENTS" --version "$1"
  AGENT_SIGNING_KEY="$(cat "$dir/key")" ci/agents.sh sign "$AGENTS" --version "$1"
  rm -r "$dir"
}

# Copies the agents in $1 to $AGENTS, if none is missing.
given_agents() {
  local file program
  for program in outpost-agent outpost-remote-agent outpost-setup; do
    for file in "$program-linux-x86_64" "$program-windows-x86_64.exe" "$program-macos-universal"; do
      [ -s "$1/$file" ] || die "$1/$file is missing"
      cp "$1/$file" "$AGENTS/"
    done
  done
  for file in outpost-viewer-windows-x86_64.exe outpost-viewer-linux-x86_64{,.deb,.rpm}; do
    [ -s "$1/$file" ] || die "$1/$file is missing"
    cp "$1/$file" "$AGENTS/"
  done
  # Only with OUTPOST_MACOS_SESSIONS: see docs/releasing.md.
  if [ -s "$1/outpost-viewer-macos-universal.dmg" ]; then
    cp "$1/outpost-viewer-macos-universal.dmg" "$AGENTS/"
  fi
  cp "$1/manifest.json" "$1/manifest.sig" "$AGENTS/"
}

main() {
  local out=dist skip_build=0 override="" version agents="" local_agents=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --out) out="$2"; shift 2 ;;
      --skip-build) skip_build=1; shift ;;
      --agents) agents="$2"; shift 2 ;;
      --local-agents) local_agents=1; shift ;;
      --version) override="$2"; shift 2 ;;
      *) die "unknown argument '$1'" ;;
    esac
  done

  version="$(ci/version.sh)"
  if [ -n "$override" ]; then
    [[ "$override" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "--version must be MAJOR.MINOR.PATCH"
    version="$override"
  fi

  [ -n "$agents" ] || [ "$local_agents" -eq 1 ] || die "give --agents DIR or --local-agents"

  for tool in cargo bun cargo-deb cargo-generate-rpm sha256sum file; do
    command -v "$tool" >/dev/null || die "$tool is required"
  done
  [ -f "$RELEASE_KEY" ] || die "$RELEASE_KEY not found"
  check_inline_key install.sh
  check_inline_key uninstall.sh

  if [ "$skip_build" -eq 0 ]; then
    (cd src/web/app && bun install --frozen-lockfile && bun run build)
    OUTPOST_VERSION_OVERRIDE="$override" \
      cargo build --release --locked --target "$TARGET" -p outpost
  fi

  rm -rf "$AGENTS"
  mkdir -p "$AGENTS"
  if [ "$local_agents" -eq 1 ]; then local_agents "$version"; else given_agents "$agents"; fi
  # The server refuses to start with agents of another version.
  grep -Eq "^[[:space:]]*\"version\": *\"$version\"" "$AGENTS/manifest.json" ||
    die "the agents are not version $version"

  local bin="${CARGO_TARGET_DIR:-target}/$TARGET/release/outpost"
  [ -x "$bin" ] || die "$bin not found; build first or drop --skip-build"
  local kind
  kind="$(file "$bin")"
  case "$kind" in
    *"statically linked"* | *"static-pie linked"*) ;;
    *) die "$bin is not statically linked: $kind" ;;
  esac
  local reported
  reported="$("$bin" --version)"
  [[ "$reported" == "outpost $version "* ]] || die "binary reports '$reported', expected version $version"

  mkdir -p "$out"
  local deb="outpost_${version}_amd64.deb"
  local rpm="outpost-${version}-1.x86_64.rpm"
  rm -f "$out/$deb" "$out/$rpm" "$out/install.sh" "$out/uninstall.sh" "$out/SHA256SUMS"

  cargo deb -p outpost --no-build --no-strip --target "$TARGET" \
    --deb-version "$version" --output "$out/$deb"
  cargo generate-rpm -p src/server/outpost --target "$TARGET" \
    --set-metadata "version = \"$version\"" --output "$out/$rpm"

  local script
  for script in install.sh uninstall.sh; do
    [ -f "$script" ] || die "$script not found"
    cp "$script" "$out/$script"
  done
  (cd "$out" && sha256sum "$deb" "$rpm" install.sh uninstall.sh > SHA256SUMS)

  echo "packaged $version into $out/:"
  ls -l "$out"
  echo "release assets (SHA256SUMS):"
  cat "$out/SHA256SUMS"
}

main "$@"
