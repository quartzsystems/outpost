#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Builds and signs what the server offers to devices.
#
#   ci/agents.sh build DIR [--version X.Y.Z]
#       Builds both agents, outpost-agent with outpost-tray inside, and
#       outpost-setup, which contains the agents, for the system this runs on,
#       into DIR under the names the manifest uses:
#       Linux x86_64 (needs musl-tools, zig and cargo-zigbuild), Windows x86_64
#       (from Git Bash) or macOS, for both of its architectures in one file. On
#       Windows and Linux also the viewer, outpost-viewer, which technicians
#       download; on Linux as packages too (needs cargo-deb and
#       cargo-generate-rpm). With OUTPOST_MACOS_SESSIONS=1 also on macOS, as a
#       disk image, and the agents there have remote desktop: see
#       docs/releasing.md.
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
  # outpost-agent has it inside.
  cargo build --release --locked --target "$target" -p outpost-tray
  case "$target" in *apple*) apple_sign "$built/outpost-tray" ;; esac
  local tray
  tray="$(cd "$built" && pwd)/outpost-tray$suffix"
  if command -v cygpath >/dev/null; then tray="$(cygpath -m "$tray")"; fi
  OUTPOST_TRAY="$tray" cargo build --release --locked --target "$target" -p outpost-agent -p outpost-remote-agent
  # Before the installer takes them in.
  case "$target" in *apple*) for program in "${PROGRAMS[@]:0:2}"; do apple_sign "$built/$program"; done ;; esac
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

# Signs one of the programs, $1, by its own name.
apple_sign() {
  ci/apple.sh sign "systems.quartz.outpost.$(basename "$1" -macos-universal | sed "s/^outpost-//")" "$1"
}

# Fails if the program $1 needs a library that a computer may not have.
needs_little() {
  local needs
  needs="$(readelf --dynamic "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p')"
  if grep -vE '^(lib(c|m|dl|rt|pthread|util)\.so\.[0-9]+|ld-linux-x86-64\.so\.2)$' <<<"$needs"; then
    die "$1 needs these libraries, which a computer may not have"
  fi
}

# Builds what the remote desktop agent runs in a desktop on Linux: itself, but
# such that it can use the desktop's libraries. The agent has it inside.
build_helper() {
  local target=x86_64-unknown-linux-gnu
  local built="${CARGO_TARGET_DIR:-target}/$target/release/outpost-remote-agent"
  cargo zigbuild --release --locked --target "$target.2.28" -p outpost-remote-agent
  needs_little "$built"
  OUTPOST_DESKTOP_HELPER="$(realpath "$built")"
  export OUTPOST_DESKTOP_HELPER
}

# Builds the viewer for Linux into directory $1, as version $2: by itself, and as
# packages. It needs a desktop's libraries, so it is not static: it is linked for
# the oldest glibc of the systems it is for.
build_viewer() {
  local dir="$1" version="$2" target=x86_64-unknown-linux-gnu
  cargo zigbuild --release --locked --target "$target.2.28" -p outpost-viewer
  local built="${CARGO_TARGET_DIR:-target}/$target/release/outpost-viewer"
  needs_little "$built"
  cp "$built" "$dir/outpost-viewer-linux-x86_64"
  cargo deb -p outpost-viewer --no-build --no-strip --target "$target" \
    --deb-version "$version" --output "$dir/outpost-viewer-linux-x86_64.deb"
  cargo generate-rpm -p src/viewer/outpost-viewer --target "$target" \
    --set-metadata "version = \"$version\"" --output "$dir/outpost-viewer-linux-x86_64.rpm"
}

# Builds the viewer for macOS as version $2: its bundle, in a disk image in
# directory $1. $3 is a directory to work in.
build_mac_viewer() {
  local dir="$1" version="$2" work="$3" target built="${CARGO_TARGET_DIR:-target}"
  local image="$dir/outpost-viewer-macos-universal.dmg" app="$3/image/Outpost Viewer.app"
  for target in aarch64-apple-darwin x86_64-apple-darwin; do
    MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --release --locked --target "$target" -p outpost-viewer
  done
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  lipo -create -output "$app/Contents/MacOS/outpost-viewer" \
    "$built/aarch64-apple-darwin/release/outpost-viewer" "$built/x86_64-apple-darwin/release/outpost-viewer"
  cp src/packaging/viewer/outpost-viewer.icns "$app/Contents/Resources/"
  sed "s/@VERSION@/$version/" src/packaging/viewer/Info.plist > "$app/Contents/Info.plist"
  plutil -lint "$app/Contents/Info.plist"
  ci/apple.sh sign systems.quartz.outpost.viewer "$app"
  ln -s /Applications "$work/image/Applications"
  # It fails now and then because something still looks at the files.
  local try
  for try in 1 2 3 4 5; do
    if hdiutil create -quiet -ov -volname "Outpost Viewer" -srcfolder "$work/image" -format UDZO "$image"; then break; fi
    [ "$try" -lt 5 ] || die "the disk image cannot be made"
    sleep 5
  done
  ci/apple.sh sign systems.quartz.outpost.viewer.image "$image"
}

# Fails unless the program $1 starts on a macOS that has no ScreenCaptureKit yet.
starts_on_older_macs() {
  local arch needs
  for arch in arm64 x86_64; do
    needs="$(otool -arch "$arch" -l "$1" | grep -B 2 ScreenCaptureKit)"
    grep -q LC_LOAD_WEAK_DYLIB <<< "$needs" ||
      die "$1 does not start on macOS 12.0: it needs ScreenCaptureKit"
  done
}

build() {
  local dir="$1" version="$2" program stage
  [ -n "${OUTPOST_AGENT_PUBLIC_KEY:-}" ] || [ -s "$KEY_FILE" ] ||
    die "there is no $KEY_FILE, and OUTPOST_AGENT_PUBLIC_KEY is not set"
  stage="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$stage'" EXIT
  mkdir -p "$dir"
  case "$(uname -s)" in
    Linux)
      build_helper
      build_target x86_64-unknown-linux-musl "$stage"
      for program in "${PROGRAMS[@]}"; do
        cp "$stage/$program" "$dir/$program-linux-x86_64"
      done
      build_viewer "$dir" "$version"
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
      # shellcheck disable=SC2064
      trap "ci/apple.sh close; rm -rf '$stage'" EXIT
      ci/apple.sh open
      # What people allow in System Settings is only kept for a program that is
      # signed with a certificate.
      if [ "${OUTPOST_MACOS_SESSIONS:-}" = 1 ] && [ -z "${OUTPOST_AGENT_PUBLIC_KEY:-}" ] &&
        ! ci/apple.sh is-signing; then
        die "OUTPOST_MACOS_SESSIONS is on, but there is no Apple certificate: see docs/releasing.md"
      fi
      build_target aarch64-apple-darwin "$stage/arm"
      build_target x86_64-apple-darwin "$stage/intel"
      # An installer contains the agents of its own architecture.
      for program in "${PROGRAMS[@]}"; do
        lipo -create -output "$dir/$program-macos-universal" \
          "$stage/arm/$program" "$stage/intel/$program"
        apple_sign "$dir/$program-macos-universal"
      done
      starts_on_older_macs "$dir/outpost-remote-agent-macos-universal"
      if [ "${OUTPOST_MACOS_SESSIONS:-}" = 1 ]; then
        build_mac_viewer "$dir" "$version" "$stage"
        ci/apple.sh notarize "$dir/outpost-viewer-macos-universal.dmg"
      fi
      for program in "${PROGRAMS[@]}"; do ci/apple.sh notarize "$dir/$program-macos-universal"; done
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
    build) build "$dir" "$version" ;;
    sign) sign "$dir" "$version" ;;
    *) die "unknown command '$command'" ;;
  esac
}

main "$@"
