#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Install, update and uninstall test for install.sh, uninstall.sh and the
# packages, in a container.
#
#   ci/install-test.sh IMAGE [DIST] [DIST_NEXT]
#
# DIST (default dist/) holds the packages of the real version; DIST_NEXT
# (default dist-next/) the same commit packaged as a higher version
# (ci/package.sh --out dist-next --version X.Y.Z). Both are served from a
# local HTTP server through OUTPOST_RELEASE_BASE. systemd does not run in the
# container, so starting the service is not checked here. The uninstall cases
# run a PostgreSQL server inside the container.
#
# The packages are built locally and not signed by the release key, so most
# cases run install.sh with OUTPOST_INSECURE_SKIP_SIGNATURE=1. The signature
# cases sign with a throwaway key and run a copy of install.sh that carries
# that key instead of the release key.

set -euo pipefail

say() { printf '\n=== %s\n' "$*"; }
fail() {
  printf 'install-test: FAIL: %s\n' "$*" >&2
  exit 1
}

# Fails if the package or its files are still installed.
expect_software_gone() {
  [ ! -e /usr/bin/outpost ] || fail "$1: /usr/bin/outpost still exists"
  [ ! -e /usr/lib/systemd/system/outpost.service ] || fail "$1: the unit still exists"
  if command -v dpkg-query >/dev/null; then
    [ "$(dpkg-query -W -f='${db:Status-Status}' outpost 2>/dev/null || true)" != installed ] ||
      fail "$1: the deb is still installed"
  else
    ! rpm -q outpost >/dev/null 2>&1 || fail "$1: the rpm is still installed"
  fi
}

# Fails unless the package, /etc/outpost, /var/lib/outpost and the user are gone.
expect_everything_gone() {
  expect_software_gone "$1"
  [ ! -e /etc/outpost ] || fail "$1: /etc/outpost still exists"
  [ ! -e /var/lib/outpost ] || fail "$1: /var/lib/outpost still exists"
  ! getent passwd outpost >/dev/null || fail "$1: user outpost still exists"
  ! getent group outpost >/dev/null || fail "$1: group outpost still exists"
}

# Points /etc/outpost/config.toml at database URL $1.
set_database_url() {
  sed -i '/^database_url = /d' /etc/outpost/config.toml
  # Top-level keys must come before the first [table].
  sed -i "0,/^\[/s||database_url = \"$1\"\n[|" /etc/outpost/config.toml
  grep -q "^database_url = \"$1\"$" /etc/outpost/config.toml || fail "could not set database_url"
}

# Installs and starts PostgreSQL 15 or newer, without systemd.
PG_PORT=5432
start_postgres() {
  if command -v apt-get >/dev/null; then
    apt-get install -y -qq postgresql >/dev/null
    local version
    version="$(ls /etc/postgresql)"
    pg_ctlcluster "$version" main start
  else
    dnf module reset -y -q postgresql >/dev/null 2>&1 || true
    dnf module enable -y -q postgresql:15 >/dev/null
    dnf install -y -q postgresql-server >/dev/null
    install -d -o postgres -g postgres /run/postgresql
    if [ ! -f /var/lib/pgsql/data/PG_VERSION ]; then
      runuser -u postgres -- initdb -D /var/lib/pgsql/data --auth-local=peer --auth-host=scram-sha-256 >/dev/null
    fi
    runuser -u postgres -- pg_ctl -D /var/lib/pgsql/data -l /tmp/postgres.log -w start >/dev/null
  fi
  psql_super -c 'select version()' | head -1
}

# psql as the postgres superuser over the local socket.
psql_super() {
  (cd / && runuser -u postgres -- psql -X -q -v ON_ERROR_STOP=1 -At -p "$PG_PORT" -d postgres "$@")
}

database_exists() {
  [ "$(psql_super -c "select count(*) from pg_database where datname = '$1'")" = 1 ]
}

# Fails unless the installed binary reports version $1.
expect_version() {
  local got
  got="$(outpost --version)"
  [[ "$got" == "outpost $1 "* ]] || fail "$2 (outpost --version: $got)"
}

# The version in a package directory, read from its SHA256SUMS.
dist_version() {
  sed -nE 's/^[0-9a-f]{64}  outpost_([0-9]+\.[0-9]+\.[0-9]+)_amd64\.deb$/\1/p' "$1/SHA256SUMS"
}

host() {
  local image="$1" dist="${2:-dist}" next="${3:-dist-next}"
  cd "$(dirname "$0")/.."
  for d in "$dist" "$next"; do
    [ -f "$d/SHA256SUMS" ] || fail "$d/SHA256SUMS missing; run ci/package.sh first"
  done
  local repo dist_abs next_abs
  repo="$(pwd)"
  dist_abs="$(cd "$dist" && pwd)"
  next_abs="$(cd "$next" && pwd)"
  # Git for Windows: hand Docker Windows paths and stop MSYS path rewriting.
  if pwd -W >/dev/null 2>&1; then
    repo="$(pwd -W)"
    dist_abs="$(cd "$dist" && pwd -W)"
    next_abs="$(cd "$next" && pwd -W)"
    export MSYS_NO_PATHCONV=1
  fi
  docker run --rm \
    -v "$repo:/repo:ro" -v "$dist_abs:/dist:ro" -v "$next_abs:/dist-next:ro" \
    "$image" bash /repo/ci/install-test.sh --inside
}

inside() {
  # shellcheck disable=SC1091
  . /etc/os-release
  say "preparing $PRETTY_NAME"
  if command -v apt-get >/dev/null; then
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq curl ca-certificates python3 systemd gnupg >/dev/null
  else
    dnf install -y -q python3 systemd util-linux gnupg2 >/dev/null
  fi

  local v1 v2 rel=/srv/release
  v1="$(dist_version /dist)"
  v2="$(dist_version /dist-next)"
  [ -n "$v1" ] && [ -n "$v2" ] || fail "cannot read versions from SHA256SUMS"
  [ "$v1" != "$v2" ] || fail "both package sets are version $v1"
  mkdir -p "$rel/v1" "$rel/v2" "$rel/bad"
  cp /dist/SHA256SUMS /dist/*.deb /dist/*.rpm "$rel/v1/"
  cp /dist-next/SHA256SUMS /dist-next/*.deb /dist-next/*.rpm "$rel/v2/"
  # A release whose checksums do not match its packages.
  cp /dist-next/*.deb /dist-next/*.rpm "$rel/bad/"
  sed -E 's/^[0-9a-f]{64}/0000000000000000000000000000000000000000000000000000000000000000/' \
    /dist-next/SHA256SUMS > "$rel/bad/SHA256SUMS"
  sign_releases "$rel"

  # No --directory: AlmaLinux 8 ships Python 3.6.
  (cd "$rel" && exec python3 -m http.server 8000 --bind 127.0.0.1 >/tmp/http.log 2>&1) &
  local up=0
  for _ in $(seq 1 50); do
    if curl -fsS -o /dev/null http://127.0.0.1:8000/v1/SHA256SUMS 2>/dev/null; then
      up=1
      break
    fi
    sleep 0.2
  done
  [ "$up" = 1 ] || fail "local HTTP server did not start: $(cat /tmp/http.log)"
  local base=http://127.0.0.1:8000 out
  # Every run below that does not unset it installs unsigned local packages.
  export OUTPOST_INSECURE_SKIP_SIGNATURE=1

  say "skipping the signature check needs OUTPOST_RELEASE_BASE"
  if out="$(bash /repo/install.sh --external-database 2>&1)"; then
    echo "$out"
    fail "OUTPOST_INSECURE_SKIP_SIGNATURE=1 was accepted without OUTPOST_RELEASE_BASE"
  fi
  echo "$out"
  grep -q "only together with OUTPOST_RELEASE_BASE" <<<"$out" || fail "the refusal did not say why"
  ! command -v outpost >/dev/null || fail "something was installed"

  say "a release signed by another key is refused by install.sh"
  if out="$(env -u OUTPOST_INSECURE_SKIP_SIGNATURE OUTPOST_RELEASE_BASE="$base/v1" \
    bash /repo/install.sh --external-database 2>&1)"; then
    echo "$out"
    fail "install.sh accepted a signature that is not by the release key"
  fi
  echo "$out"
  grep -q "nothing was installed" <<<"$out" || fail "the refusal did not say nothing was installed"
  ! command -v outpost >/dev/null || fail "something was installed"

  say "a release without a signature is refused"
  if out="$(env -u OUTPOST_INSECURE_SKIP_SIGNATURE OUTPOST_RELEASE_BASE="$base/bad" \
    bash "$SIGNED_INSTALL" --external-database 2>&1)"; then
    echo "$out"
    fail "install.sh accepted a release without SHA256SUMS.asc"
  fi
  echo "$out"
  grep -q "SHA256SUMS.asc.*nothing was installed" <<<"$out" || fail "the refusal did not name the missing signature"
  ! command -v outpost >/dev/null || fail "something was installed"

  say "a SHA256SUMS changed after signing is refused"
  if out="$(env -u OUTPOST_INSECURE_SKIP_SIGNATURE OUTPOST_RELEASE_BASE="$base/tampered" \
    bash "$SIGNED_INSTALL" --external-database 2>&1)"; then
    echo "$out"
    fail "install.sh accepted a tampered SHA256SUMS"
  fi
  echo "$out"
  grep -q "valid signature.*nothing was installed" <<<"$out" || fail "the refusal did not name the signature"
  ! command -v outpost >/dev/null || fail "something was installed"

  say "fresh install of $v1 (external database, signature checked)"
  out="$(env -u OUTPOST_INSECURE_SKIP_SIGNATURE OUTPOST_RELEASE_BASE="$base/v1" \
    bash "$SIGNED_INSTALL" --external-database)"
  echo "$out"
  grep -q "signature verified" <<<"$out" || fail "the signature was not reported as verified"
  expect_version "$v1" "fresh install"
  id outpost >/dev/null || fail "outpost user missing"
  [ "$(stat -c '%a %U' /etc/outpost/master.key)" = "600 outpost" ] || fail "master.key permissions"
  [ "$(stat -c '%a %G' /etc/outpost/config.toml)" = "640 outpost" ] || fail "config.toml permissions"
  [ -d /var/lib/outpost ] || fail "/var/lib/outpost missing"
  grep -q "\"version\": *\"$v1\"" /usr/share/outpost/agents/manifest.json || fail "no agents of version $v1"
  [ -s /usr/share/outpost/agents/manifest.sig ] || fail "the agents' manifest is not signed"
  [ -s /usr/share/outpost/agents/outpost-setup-linux-x86_64 ] || fail "outpost-setup missing"
  grep -q "If the reverse proxy is on another machine" <<<"$out" || fail "nothing was said about a proxy elsewhere"

  say "re-run is a no-op"
  local key_before
  key_before="$(sha256sum /etc/outpost/master.key)"
  out="$(OUTPOST_RELEASE_BASE="$base/v1" bash /repo/install.sh 2>&1)"
  echo "$out"
  grep -q "up to date" <<<"$out" || fail "second run did not report up to date"
  grep -q "WARNING: not checking the signature" <<<"$out" || fail "skipping the signature check printed no warning"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_before" ] || fail "master.key changed on re-run"

  say "edit config, add state"
  sed -i 's|^public_url = .*|public_url = "https://docs.install-test.example"|' /etc/outpost/config.toml
  echo '# edited by install-test' >> /etc/outpost/config.toml
  echo "marker $$" > /var/lib/outpost/install-test-marker
  local config_sum key_sum marker_sum
  config_sum="$(sha256sum /etc/outpost/config.toml)"
  key_sum="$(sha256sum /etc/outpost/master.key)"
  marker_sum="$(sha256sum /var/lib/outpost/install-test-marker)"

  say "a corrupted release is refused"
  if OUTPOST_RELEASE_BASE="$base/bad" bash /repo/install.sh; then
    fail "install.sh accepted a package with a wrong checksum"
  fi
  expect_version "$v1" "version changed after the refused install"

  say "update to $v2"
  out="$(OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh)"
  echo "$out"
  grep -q "updated Outpost from $v1 to $v2" <<<"$out" || fail "update not reported"
  expect_version "$v2" "update"
  grep -q "\"version\": *\"$v2\"" /usr/share/outpost/agents/manifest.json || fail "the agents were not updated"
  [ "$(sha256sum /etc/outpost/config.toml)" = "$config_sum" ] || fail "config.toml changed on update"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_sum" ] || fail "master.key changed on update"
  [ "$(sha256sum /var/lib/outpost/install-test-marker)" = "$marker_sum" ] || fail "state marker changed on update"
  grep -q '^# edited by install-test$' /etc/outpost/config.toml || fail "config edit lost"

  say "no silent downgrade"
  if OUTPOST_RELEASE_BASE="$base/v1" bash /repo/install.sh; then
    fail "install.sh downgraded without OUTPOST_ALLOW_DOWNGRADE"
  fi
  expect_version "$v2" "version changed after the refused downgrade"

  uninstall_tests "$base" "$v2"

  say "PASS on $PRETTY_NAME: install $v1, no-op re-run, update to $v2 with config, key and state kept, local PostgreSQL setup, every uninstall case"
}

# Signs v1 and v2 under release dir $1 with a throwaway key, adds a release
# whose SHA256SUMS was changed after signing, and writes SIGNED_INSTALL: a copy
# of install.sh carrying the throwaway key in place of the release key.
SIGNED_INSTALL=/tmp/install-test-signed.sh
sign_releases() {
  local rel="$1" d
  export GNUPGHOME=/tmp/install-test-gnupg
  install -d -m 700 "$GNUPGHOME"
  gpg --batch --quiet --pinentry-mode loopback --passphrase '' \
    --quick-gen-key "Outpost install test" ed25519 sign never
  gpg --batch --armor --export "Outpost install test" > /tmp/install-test-key.asc
  for d in v1 v2; do
    gpg --batch --yes --armor --detach-sign --output "$rel/$d/SHA256SUMS.asc" "$rel/$d/SHA256SUMS"
  done
  mkdir -p "$rel/tampered"
  cp /dist-next/*.deb /dist-next/*.rpm "$rel/v2/SHA256SUMS.asc" "$rel/tampered/"
  { cat "$rel/v2/SHA256SUMS"; echo "0000000000000000000000000000000000000000000000000000000000000000  extra"; } \
    > "$rel/tampered/SHA256SUMS"
  unset GNUPGHOME

  awk -v keyfile=/tmp/install-test-key.asc '
    /^-----BEGIN PGP PUBLIC KEY BLOCK-----$/ {
      while ((getline line < keyfile) > 0) print line
      skip = 1
      next
    }
    skip && /^-----END PGP PUBLIC KEY BLOCK-----$/ { skip = 0; next }
    !skip { print }
  ' /repo/install.sh > "$SIGNED_INSTALL"
  grep -qF "$(sed -n 3p /tmp/install-test-key.asc)" "$SIGNED_INSTALL" || fail "the test key is not in $SIGNED_INSTALL"
  ! cmp -s /repo/install.sh "$SIGNED_INSTALL" || fail "$SIGNED_INSTALL still carries the release key"
}

uninstall_tests() {
  local base="$1" v2="$2" out config_sum key_sum marker_sum
  config_sum="$(sha256sum /etc/outpost/config.toml)"
  key_sum="$(sha256sum /etc/outpost/master.key)"
  marker_sum="$(sha256sum /var/lib/outpost/install-test-marker)"

  say "uninstall rejects unknown and misplaced flags"
  if bash /repo/uninstall.sh --purge </dev/null; then fail "an unknown flag was accepted"; fi
  if bash /repo/uninstall.sh --skip-database </dev/null; then fail "--skip-database without --delete-data was accepted"; fi
  expect_version "$v2" "a rejected flag changed something"

  say "default uninstall keeps config, key, state and user"
  out="$(bash /repo/uninstall.sh </dev/null)"
  echo "$out"
  expect_software_gone "default uninstall"
  [ "$(sha256sum /etc/outpost/config.toml)" = "$config_sum" ] || fail "config.toml changed or lost on uninstall"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_sum" ] || fail "master.key changed or lost on uninstall"
  [ "$(sha256sum /var/lib/outpost/install-test-marker)" = "$marker_sum" ] || fail "state marker lost on uninstall"
  id outpost >/dev/null || fail "user outpost removed by the default uninstall"
  grep -q "/etc/outpost/master.key" <<<"$out" || fail "the kept files were not listed"

  say "uninstall when the package is already gone"
  out="$(bash /repo/uninstall.sh </dev/null)"
  echo "$out"
  grep -q "not installed" <<<"$out" || fail "did not say it is not installed"

  say "reinstall brings everything back"
  OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh --external-database
  expect_version "$v2" "reinstall"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_sum" ] || fail "master.key changed on reinstall"
  [ "$(sha256sum /etc/outpost/config.toml)" = "$config_sum" ] || fail "config.toml changed on reinstall"
  [ "$(sha256sum /var/lib/outpost/install-test-marker)" = "$marker_sum" ] || fail "state marker changed on reinstall"

  say "--delete-data without a terminal and without --yes refuses"
  set_database_url "postgres://outpost:secret@127.0.0.1:1/outpost"
  if setsid bash /repo/uninstall.sh --delete-data </dev/null; then
    fail "--delete-data deleted without confirmation"
  fi
  expect_version "$v2" "a refused --delete-data removed the package"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_sum" ] || fail "a refused --delete-data touched master.key"

  say "--delete-data with the database unreachable stops with nothing removed"
  if out="$(bash /repo/uninstall.sh --delete-data --yes </dev/null 2>&1)"; then
    echo "$out"
    fail "--delete-data went ahead without reaching the database"
  fi
  echo "$out"
  grep -q "cannot reach" <<<"$out" || fail "the failure did not say the database is unreachable"
  ! grep -q secret <<<"$out" || fail "the database password was printed"
  expect_version "$v2" "an unreachable database still removed the package"
  [ "$(sha256sum /etc/outpost/master.key)" = "$key_sum" ] || fail "master.key touched"
  [ -f /var/lib/outpost/install-test-marker ] || fail "state touched"
  id outpost >/dev/null || fail "user touched"

  say "--skip-database deletes the local files and leaves the database"
  out="$(bash /repo/uninstall.sh --delete-data --yes --skip-database </dev/null)"
  echo "$out"
  expect_everything_gone "--skip-database"
  grep -q "NOT touched" <<<"$out" || fail "did not report the database as untouched"

  say "uninstall when nothing is installed"
  bash /repo/uninstall.sh </dev/null || fail "uninstall with nothing installed failed"
  bash /repo/uninstall.sh --delete-data --yes </dev/null || fail "--delete-data with nothing installed failed"

  say "a fresh install sets up the local PostgreSQL"
  start_postgres
  out="$(OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh </dev/null)"
  echo "$out"
  expect_version "$v2" "install with a local database"
  grep -Eq '^database_url = "postgres://outpost:[A-Za-z0-9]{24,}@127\.0\.0\.1:[0-9]+/outpost"$' /etc/outpost/config.toml ||
    fail "database_url was not written"
  [ "$(stat -c '%a %G' /etc/outpost/config.toml)" = "640 outpost" ] || fail "config.toml permissions changed"
  [ "$(psql_super -d outpost -c "select count(*) from information_schema.tables where table_name = 'companies'")" = 1 ] ||
    fail "the database was not migrated"
  [ "$(psql_super -c "select pg_get_userbyid(datdba) from pg_database where datname = 'outpost'")" = outpost ] ||
    fail "database outpost is not owned by role outpost"
  grep -q "outpost: added by install.sh" "$(psql_super -c 'show hba_file')" || fail "pg_hba.conf was not updated"
  ! grep -Eq 'postgres://outpost:[A-Za-z0-9]{24,}' <<<"$out" || fail "the database password was printed"
  grep -q "admin create" <<<"$out" || fail "the next step was not printed"

  say "a re-run leaves PostgreSQL and the configuration alone"
  config_sum="$(sha256sum /etc/outpost/config.toml)"
  out="$(OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh </dev/null)"
  grep -q "up to date" <<<"$out" || fail "re-run did not report up to date"
  [ "$(sha256sum /etc/outpost/config.toml)" = "$config_sum" ] || fail "re-run changed config.toml"

  say "--delete-data drops a database the configured role owns"
  out="$(bash /repo/uninstall.sh --delete-data --yes </dev/null)"
  echo "$out"
  expect_everything_gone "--delete-data"
  ! database_exists outpost || fail "database outpost still exists"
  [ "$(psql_super -c "select count(*) from pg_roles where rolname = 'outpost'")" = 1 ] ||
    fail "the PostgreSQL role was dropped"

  say "a fresh install refuses a outpost database that already holds data"
  psql_super -c "create database outpost owner outpost"
  psql_super -d outpost -c "create table leftover (id int)" -c "alter table leftover owner to outpost"
  if OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh </dev/null; then
    fail "install.sh reused a database that holds data"
  fi
  ! command -v outpost >/dev/null || fail "the package was installed although the database was refused"
  [ "$(psql_super -d outpost -c "select count(*) from pg_tables where tablename = 'leftover'")" = 1 ] ||
    fail "the existing data was touched"
  psql_super -c "drop database outpost"

  say "--delete-data drops a database the role does not own, as the local superuser"
  psql_super -c "alter role outpost password 'pw-given'"
  psql_super -c "create database outpost"
  psql_super -d outpost -c "grant all on database outpost to outpost" -c "alter schema public owner to outpost"
  # OUTPOST_DATABASE_URL: use this database instead of setting one up.
  OUTPOST_DATABASE_URL="postgres://outpost:pw-given@127.0.0.1:$PG_PORT/outpost" \
    OUTPOST_RELEASE_BASE="$base/v2" bash /repo/install.sh </dev/null >/dev/null
  grep -q "^database_url = \"postgres://outpost:pw-given@127.0.0.1:$PG_PORT/outpost\"$" /etc/outpost/config.toml ||
    fail "OUTPOST_DATABASE_URL was not written"
  [ "$(psql_super -d outpost -c "select count(*) from information_schema.tables where table_name = 'companies'")" = 1 ] ||
    fail "the given database was not migrated"
  out="$(bash /repo/uninstall.sh --delete-data --yes </dev/null)"
  echo "$out"
  expect_everything_gone "--delete-data (not owner)"
  ! database_exists outpost || fail "database outpost still exists"
  grep -q "local postgres superuser" <<<"$out" || fail "the superuser path was not reported"
}

main() {
  if [ "${1:-}" = "--inside" ]; then
    inside
  elif [ "$#" -ge 1 ]; then
    host "$@"
  else
    echo "usage: ci/install-test.sh IMAGE [DIST] [DIST_NEXT]" >&2
    exit 2
  fi
}

main "$@"
