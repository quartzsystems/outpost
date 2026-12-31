#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Signs what is for macOS, and has Apple notarize it.
#
#   ci/apple.sh open              takes the certificates into a keychain of its own
#   ci/apple.sh sign ID PATH      signs a program, a bundle or a disk image as ID
#   ci/apple.sh notarize FILE...  has Apple look at them; staples disk images
#   ci/apple.sh is-signing        succeeds if there is a certificate to sign with
#   ci/apple.sh close             deletes that keychain
#
# With these, which only the release workflow has (see docs/releasing.md):
#   APPLE_DEVELOPER_ID_APPLICATION, APPLE_DEVELOPER_ID_INSTALLER  .p12 as base64
#   APPLE_CERTIFICATE_PASSWORD   of both
#   APPLE_API_KEY, APPLE_API_KEY_ID, APPLE_API_ISSUER_ID   for notarizing
# Without them everything is signed only locally, which is enough for a test on
# the Mac that built it, and nothing is notarized.

set -euo pipefail

HOLD="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/outpost-apple"
KEYCHAIN="$HOLD/signing.keychain-db"

die() {
  echo "apple.sh: $*" >&2
  exit 1
}

take_in() {
  printf '%s' "$1" | base64 --decode > "$HOLD/certificate.p12"
  security import "$HOLD/certificate.p12" -k "$KEYCHAIN" -P "$APPLE_CERTIFICATE_PASSWORD" \
    -T /usr/bin/codesign -T /usr/bin/productsign > /dev/null
  rm -f "$HOLD/certificate.p12"
}

open_keychain() {
  if [ -z "${APPLE_DEVELOPER_ID_APPLICATION:-}" ]; then
    echo "apple.sh: no certificate is given: signing locally only"
    return
  fi
  [ -n "${APPLE_CERTIFICATE_PASSWORD:-}" ] || die "APPLE_CERTIFICATE_PASSWORD is not set"
  close_keychain
  install -d -m 700 "$HOLD"
  local password
  password="$(openssl rand -hex 24)"
  security create-keychain -p "$password" "$KEYCHAIN"
  security set-keychain-settings -t 21600 "$KEYCHAIN"
  security unlock-keychain -p "$password" "$KEYCHAIN"
  take_in "$APPLE_DEVELOPER_ID_APPLICATION"
  # For a .pkg, of which there is none yet.
  [ -z "${APPLE_DEVELOPER_ID_INSTALLER:-}" ] || take_in "$APPLE_DEVELOPER_ID_INSTALLER"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$KEYCHAIN" > /dev/null
  local others
  others="$(security list-keychains -d user | tr -d '" ')"
  # shellcheck disable=SC2086
  security list-keychains -d user -s "$KEYCHAIN" $others
  [ -n "$(identity)" ] || die "APPLE_DEVELOPER_ID_APPLICATION holds no Developer ID Application certificate"
}

close_keychain() {
  if [ -e "$KEYCHAIN" ]; then security delete-keychain "$KEYCHAIN"; fi
  rm -rf "$HOLD"
}

identity() {
  [ -e "$KEYCHAIN" ] || return 0
  security find-identity -v -p codesigning "$KEYCHAIN" | awk '/Developer ID Application/ { print $2; exit }'
}

sign() {
  local id="$1" path="$2" who
  who="$(identity)"
  if [ -n "$who" ]; then
    codesign --force --options runtime --timestamp --keychain "$KEYCHAIN" --sign "$who" --identifier "$id" "$path"
  else
    codesign --force --sign - --identifier "$id" "$path"
  fi
  codesign --verify --strict "$path"
}

notarize() {
  if [ -z "$(identity)" ]; then return; fi
  [ -n "${APPLE_API_KEY:-}" ] && [ -n "${APPLE_API_KEY_ID:-}" ] && [ -n "${APPLE_API_ISSUER_ID:-}" ] ||
    die "APPLE_API_KEY, APPLE_API_KEY_ID and APPLE_API_ISSUER_ID are needed to notarize"
  local key="$HOLD/key.p8" file sent
  (umask 077; printf '%s\n' "$APPLE_API_KEY" > "$key")
  for file in "$@"; do
    sent="$file"
    case "$file" in
      *.dmg) ;;
      # Apple takes a program only inside something. Nothing can be stapled to
      # it: macOS asks Apple when it is started for the first time.
      *) sent="$HOLD/$(basename "$file").zip"; ditto -c -k "$file" "$sent" ;;
    esac
    xcrun notarytool submit "$sent" --wait --key "$key" --key-id "$APPLE_API_KEY_ID" \
      --issuer "$APPLE_API_ISSUER_ID" | tee "$HOLD/said"
    grep -q 'status: Accepted' "$HOLD/said" || die "Apple did not accept $file"
    case "$file" in *.dmg) xcrun stapler staple "$file" ;; esac
  done
  rm -f "$key"
}

command="${1:-}"
[ "$#" -eq 0 ] || shift
case "$command" in
  open) open_keychain ;;
  sign) [ "$#" -eq 2 ] || die "usage: apple.sh sign ID PATH"; sign "$@" ;;
  notarize) notarize "$@" ;;
  is-signing) [ -n "$(identity)" ] ;;
  close) close_keychain ;;
  *) die "unknown command '$command'" ;;
esac
