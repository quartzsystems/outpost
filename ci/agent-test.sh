#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# End-to-end test of the agents on the system this runs on: installs them as
# real services, updates them, breaks an update and removes them again.
#
#   sudo ci/agent-test.sh BIN AGENTS AGENTS_NEXT
#
# BIN holds debug builds of outpost and tls-proxy. AGENTS and AGENTS_NEXT are
# directories from ci/agents.sh, unsigned, the second of a higher version; the
# agents in them must trust the other half of AGENT_SIGNING_KEY, a throwaway
# key. DATABASE_URL names an empty PostgreSQL database.
#
# It adds a certificate authority to the system's trust store and needs root
# or administrator rights. Meant for machines that are thrown away afterwards.

set -euo pipefail

# Git Bash rewrites values that look like paths for the Windows programs it
# starts, and one key in 64 begins with a slash.
export MSYS2_ENV_CONV_EXCL="AGENT_SIGNING_KEY;OUTPOST_AGENT_PUBLIC_KEY"

cd "$(dirname "$0")/.."

PORT=18090
TLS_PORT=18443
URL="https://localhost:$TLS_PORT"
API="http://127.0.0.1:$PORT/api/v1"
PASSWORD="correct horse battery staple"

case "$(uname -s)" in
  Linux) system=linux; arch=x86_64; suffix="" ;;
  Darwin) system=macos; arch=universal; suffix="" ;;
  *) system=windows; arch=x86_64; suffix=.exe ;;
esac

say() { printf '\n=== %s\n' "$*"; }
fail() {
  printf 'agent-test: FAIL: %s\n' "$*" >&2
  show_logs >&2
  exit 1
}

show_logs() {
  echo "--- server"; tail -n 30 "$work/server.log" || true
  case "$system" in
    linux) journalctl --no-pager -n 40 -u outpost-agent -u outpost-remote-agent || true ;;
    macos) tail -n 40 "/Library/Application Support/Outpost/"*.log || true ;;
    windows) tail -n 40 /c/ProgramData/Outpost/*.log || true ;;
  esac
}

# A path as programs of this system want it.
native() {
  if [ "$system" = windows ]; then cygpath -m "$1"; else echo "$1"; fi
}

stop_server() {
  if [ -n "${server:-}" ]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
    server=""
  fi
}

# Serves the agents in directory $1.
start_server() {
  stop_server
  OUTPOST_AGENTS_DIR="$(native "$1")" OUTPOST_AGENTS_UPDATE_SPREAD=1 \
    OUTPOST_LISTEN="127.0.0.1:$PORT" OUTPOST_MASTER_KEY_FILE="$(native "$work/master.key")" \
    OUTPOST_DATABASE_URL="$DATABASE_URL" \
    "$bin/outpost$suffix" serve >> "$work/server.log" 2>&1 &
  server=$!
  local _
  for _ in $(seq 150); do
    if curl -fs "$API/health" > /dev/null; then return; fi
    sleep 0.2
  done
  fail "the server does not answer"
}

# A call to the API as the administrator: METHOD PATH [JSON].
call() {
  local data=()
  if [ -n "${3:-}" ]; then data=(-H "content-type: application/json" --data "$3"); fi
  curl -sS --fail-with-body -X "$1" -b "$cookie" -H "x-csrf-token: $csrf" ${data[@]+"${data[@]}"} "$API$2" ||
    fail "$1 $2"
}

# Waits up to $1 seconds until the device, or with $2 the audit log, is as the
# jq filter $3 wants it.
wait_for() {
  local limit="$1" path="$2" filter="$3" what="$4" began=$SECONDS answer
  while :; do
    answer="$(call GET "$path")"
    if [ "$(jq -r "$filter" <<< "$answer")" = true ]; then
      echo "ok: $what (after $((SECONDS - began)) s)"
      return
    fi
    if [ $((SECONDS - began)) -ge "$limit" ]; then
      echo "$answer" >&2
      fail "not within $limit s: $what"
    fi
    sleep 0.5
  done
}

online() {
  wait_for "$1" /rmm/devices '.items | length == 1 and
    (.[0].agents | .rmm.online and .remote.online and
      .rmm.version == "'"$2"'" and .remote.version == "'"$2"'")' "both agents are online with $2"
}

# Adds the authority to what this system trusts.
trust() {
  case "$system" in
    linux)
      if [ -d /etc/pki/ca-trust/source/anchors ]; then
        cp "$1" /etc/pki/ca-trust/source/anchors/outpost-test.crt && update-ca-trust
      else
        cp "$1" /usr/local/share/ca-certificates/outpost-test.crt && update-ca-certificates > /dev/null
      fi
      ;;
    macos) security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain "$1" ;;
    windows) MSYS_NO_PATHCONV=1 certutil.exe -addstore Root "$(native "$1")" > /dev/null ;;
  esac
}

make_certificates() {
  (
    cd "$work"
    export MSYS_NO_PATHCONV=1
    # Every extension by name, none from the system's openssl.cnf: macOS
    # refuses an authority with one missing or there twice.
    printf '%s\n' "[req]" "distinguished_name = name" "prompt = no" "[name]" \
      "CN = Outpost test authority" "[authority]" "basicConstraints = critical,CA:TRUE" \
      "keyUsage = critical,keyCertSign,cRLSign" "subjectKeyIdentifier = hash" > ca.cnf
    openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 7 -config ca.cnf \
      -extensions authority -keyout ca.key -out ca.crt
    printf '%s\n' "[req]" "distinguished_name = name" "prompt = no" "[name]" \
      "CN = localhost" > tls.cnf
    openssl req -newkey rsa:2048 -nodes -config tls.cnf -keyout tls.key -out tls.csr
    printf '%s\n' "subjectAltName = DNS:localhost" "basicConstraints = critical,CA:FALSE" \
      "extendedKeyUsage = serverAuth" "keyUsage = critical,digitalSignature,keyEncipherment" \
      "subjectKeyIdentifier = hash" "authorityKeyIdentifier = keyid" > tls.ext
    openssl x509 -req -sha256 -in tls.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 7 \
      -extfile tls.ext -out tls.crt
  ) > "$work/openssl.log" 2>&1 || { cat "$work/openssl.log"; exit 1; }
}

# The state of both services, as "running running".
services() {
  case "$system" in
    linux)
      echo "$(systemctl is-active outpost-agent)" "$(systemctl is-active outpost-remote-agent)" |
        sed 's/\bactive\b/running/g'
      ;;
    macos)
      local label
      for label in agent remote-agent; do
        launchctl print "system/systems.quartz.outpost.$label" 2>/dev/null |
          sed -n 's/^[[:space:]]*state = //p' | head -n 1
      done | xargs
      ;;
    windows)
      local name
      for name in OutpostAgent OutpostRemoteAgent; do
        powershell.exe -NoProfile -Command "(Get-Service $name).Status" | tr -d '\r' | tr '[:upper:]' '[:lower:]'
      done | xargs
      ;;
  esac
}

expect_nothing_left() {
  local path paths
  case "$system" in
    linux)
      paths=(/opt/outpost-agent /etc/outpost-agent /var/lib/outpost-agent
        /etc/systemd/system/outpost-agent.service /etc/systemd/system/outpost-remote-agent.service)
      ;;
    macos)
      paths=(/Library/Outpost "/Library/Application Support/Outpost"
        /Library/LaunchDaemons/systems.quartz.outpost.agent.plist
        /Library/LaunchDaemons/systems.quartz.outpost.remote-agent.plist)
      ;;
    windows)
      paths=("/c/Program Files/Outpost" /c/ProgramData/Outpost)
      ! reg.exe query 'HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Outpost' > /dev/null 2>&1 ||
        fail "$1: still in Installed apps"
      [ -z "$(powershell.exe -NoProfile -Command '(Get-Service Outpost*).Name' | tr -d '\r')" ] ||
        fail "$1: a service is left"
      ;;
  esac
  for path in "${paths[@]}"; do
    [ ! -e "$path" ] || fail "$1: $path is left"
  done
  local running
  if [ "$system" = windows ]; then
    running="$(powershell.exe -NoProfile -Command '(Get-Process outpost-*agent*).Name' | tr -d '\r')"
  else
    running="$(pgrep -f 'outpost-(remote-)?agent( worker)?$' || true)"
  fi
  [ -z "$running" ] || fail "$1: an agent still runs: $running"
  echo "ok: $1: nothing is left"
}

# A new token for the site.
new_token() {
  call POST /rmm/enrollment-tokens \
    "{\"company_id\":\"$company\",\"site_id\":\"$site\"${1:-}}" > "$work/token.json"
  token="$(jq -r '.installers[0].download_url' "$work/token.json" | sed 's/.*token=//')"
}

main() {
  bin="$(cd "$1" && pwd)"
  local current next broken file
  [ -n "${AGENT_SIGNING_KEY:-}" ] && [ -n "${OUTPOST_AGENT_PUBLIC_KEY:-}" ] ||
    { echo "AGENT_SIGNING_KEY and OUTPOST_AGENT_PUBLIC_KEY must be set" >&2; exit 1; }
  work="$(mktemp -d)"
  trap 'stop_server; kill ${proxy:-} 2>/dev/null || true' EXIT

  current="$(ci/version.sh)"
  next="$(awk -F. '{ print $1 "." $2 "." $3 + 1 }' <<< "$current")"
  broken="$(awk -F. '{ print $1 "." $2 "." $3 + 2 }' <<< "$current")"
  local setup="$work/current/outpost-setup-$system-$arch$suffix"
  cp -R "$2" "$work/current"
  cp -R "$3" "$work/next"
  # Programs that start and end at once: outpost-setup knows no "worker".
  mkdir "$work/broken"
  for file in outpost-agent outpost-remote-agent outpost-setup; do
    cp "$setup" "$work/broken/$file-$system-$arch$suffix"
  done
  "$bin/agent-manifest$suffix" sign "$(native "$work/current")" "$current"
  "$bin/agent-manifest$suffix" sign "$(native "$work/next")" "$next"
  "$bin/agent-manifest$suffix" sign "$(native "$work/broken")" "$broken"
  chmod -R a+rX "$work"

  say "a server with TLS in front of it"
  make_certificates
  trust "$work/ca.crt"
  head -c 32 /dev/urandom | base64 > "$work/master.key"
  chmod 600 "$work/master.key"
  export OUTPOST_MASTER_KEY_FILE OUTPOST_DATABASE_URL="$DATABASE_URL"
  OUTPOST_MASTER_KEY_FILE="$(native "$work/master.key")"
  "$bin/outpost$suffix" migrate
  echo "$PASSWORD" | "$bin/outpost$suffix" admin create --email admin@example.com --first-name Admin --last-name ""
  start_server "$work/current"
  "$bin/tls-proxy$suffix" "127.0.0.1:$TLS_PORT" "127.0.0.1:$PORT" \
    "$(native "$work/tls.crt")" "$(native "$work/tls.key")" &
  proxy=$!

  curl -sS --fail-with-body -D "$work/headers" -H "content-type: application/json" \
    --data "{\"email\":\"admin@example.com\",\"password\":\"$PASSWORD\"}" "$API/auth/login" > "$work/login.json"
  csrf="$(jq -r .csrf_token "$work/login.json")"
  cookie="$(sed -n 's/^[Ss]et-[Cc]ookie: \([^;]*\).*/\1/p' "$work/headers" | head -n 1)"
  call PUT /settings/branding "{\"radius\":\"md\",\"site_url\":\"$URL\"}" > /dev/null
  company="$(call POST /companies '{"name":"Acme"}' | jq -r .id)"
  site="$(call POST "/companies/$company/sites" '{"name":"Head office","address_1":"1 Main St"}' | jq -r .id)"

  say "a refused token installs nothing, and the installer says why"
  new_token
  call DELETE "/rmm/enrollment-tokens/$(jq -r .token.id "$work/token.json")" > /dev/null
  chmod +x "$setup"
  if "$setup" install --silent --url "$URL" --token "$token" 2> "$work/refused"; then
    fail "installed with a revoked token"
  fi
  cat "$work/refused"
  grep -q revoked "$work/refused" || fail "it does not say that the token was revoked"
  expect_nothing_left "after a refusal"

  say "install, by its own file name"
  new_token
  local named="$work/outpost-setup--localhost_$TLS_PORT--$token$suffix"
  cp "$setup" "$named"
  "$named" install --silent
  online 5 "$current"
  [ "$(services)" = "running running" ] || fail "the services: $(services)"
  call GET /rmm/devices | jq '.items[0] | {name, os_name, os_version, arch, device_type, is_virtual, last_user, last_restart}' |
    tee "$work/facts.json"
  jq -e '(.name | length > 0) and (.os_name | length > 0) and (.last_restart | length > 0)' \
    "$work/facts.json" > /dev/null || fail "facts are missing"
  if [ -n "${EXPECT_FACTS:-}" ]; then
    jq -e "$EXPECT_FACTS" "$work/facts.json" > /dev/null || fail "not as expected: $EXPECT_FACTS"
  fi
  if [ "$system" != windows ]; then
    file=/etc/outpost-agent/device.toml
    [ "$system" = linux ] || file="/Library/Application Support/Outpost/device.toml"
    # shellcheck disable=SC2012
    [ "$(ls -ln "$file" | awk '{ print substr($1, 1, 10), $3 }')" = "-rw------- 0" ] ||
      fail "others can read $file"
  else
    MSYS_NO_PATHCONV=1 icacls.exe 'C:\ProgramData\Outpost\device.toml' | tee "$work/acl"
    ! grep -Eiq 'Users|Everyone|Authenticated' "$work/acl" || fail "others can read device.toml"
  fi

  say "installing again keeps the device"
  local id
  id="$(call GET /rmm/devices | jq -r '.items[0].id')"
  "$named" install --silent
  online 5 "$current"
  [ "$(call GET /rmm/devices | jq -r '.items[0].id')" = "$id" ] || fail "it is another device now"

  say "a service that is stopped shows as offline"
  case "$system" in
    linux) systemctl stop outpost-remote-agent ;;
    macos) launchctl bootout system/systems.quartz.outpost.remote-agent ;;
    windows) powershell.exe -NoProfile -Command 'Stop-Service OutpostRemoteAgent' ;;
  esac
  wait_for 5 /rmm/devices '.items[0].agents | .rmm.online and (.remote.online | not)' \
    "the remote agent is offline"
  case "$system" in
    linux) systemctl start outpost-remote-agent ;;
    macos) launchctl bootstrap system /Library/LaunchDaemons/systems.quartz.outpost.remote-agent.plist ;;
    windows) powershell.exe -NoProfile -Command 'Start-Service OutpostRemoteAgent' ;;
  esac
  online 15 "$current"

  say "update to $next"
  start_server "$work/next"
  online 90 "$next"

  say "an update that does not work is rolled back"
  start_server "$work/broken"
  wait_for 90 "/admin/activity-log?per_page=50" \
    '[.items[] | select(.action == "device.update_rolled_back") | .detail.agent] | unique == ["remote", "rmm"]' \
    "both agents report the update they undid"
  online 30 "$next"

  say "uninstall"
  local installed
  case "$system" in
    linux) installed=/opt/outpost-agent/outpost-setup ;;
    macos) installed=/Library/Outpost/outpost-setup ;;
    windows) installed="/c/Program Files/Outpost/outpost-setup.exe" ;;
  esac
  "$installed" uninstall --silent
  expect_nothing_left "after uninstalling"
  wait_for 5 /rmm/devices '.items[0].agents | (.rmm.online or .remote.online) | not' "the device is offline"

  say "install with the script"
  start_server "$work/current"
  new_token
  if [ "$system" = windows ]; then
    jq -r '.installers[] | select(.system == "windows") | .command' "$work/token.json" > "$work/install.cmd"
    MSYS_NO_PATHCONV=1 cmd.exe /d /c "$(native "$work/install.cmd")"
  else
    jq -r ".installers[] | select(.system == \"$system\") | .command" "$work/token.json" | sed 's/sudo //' > "$work/install"
    cat "$work/install"
    bash "$work/install"
  fi
  online 5 "$current"
  [ "$(call GET /rmm/devices | jq -r '.items[0].id')" = "$id" ] || fail "the same machine became another device"
  "$installed" uninstall --silent
  expect_nothing_left "at the end"

  say "all good"
}

main "$@"
