#!/bin/sh
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Installs the Outpost agents on Linux and macOS. The server fills in what is
# between @ signs and serves this as /install/unix.sh.

set -eu

fail() {
  echo "outpost: $1" >&2
  exit 1
}

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1"
  else
    fail "this needs curl or wget"
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

# Called on the last line, so that a download cut short runs nothing.
main() {
  url='@URL@'
  token='@TOKEN@'
  case "$(uname -s)" in
    Linux)
      system=linux
      sha256='@SHA256_LINUX@'
      [ "$(uname -m)" = x86_64 ] || fail "there are agents for x86_64 only, not for $(uname -m)"
      ;;
    Darwin)
      system=macos
      sha256='@SHA256_MACOS@'
      ;;
    *) fail "there are no agents for $(uname -s)" ;;
  esac
  [ "$(id -u)" -eq 0 ] || fail "this needs root rights: run it with sudo"

  directory="$(mktemp -d)"
  trap 'rm -rf "$directory"' EXIT
  setup="$directory/outpost-setup"
  fetch "$url/download/outpost-setup/$system?token=$token" "$setup" ||
    fail "the installer could not be downloaded from $url"
  [ "$(sha256_of "$setup")" = "$sha256" ] || fail "the downloaded installer is damaged"
  chmod 0755 "$setup"
  # Its standard input would be the rest of this script.
  "$setup" install --silent --url "$url" --token "$token" </dev/null
  echo "This device is connected to Outpost."
}

main
