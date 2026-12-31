#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# End-to-end test of the agents on the system this runs on: installs them as
# real services, compares what they report with what the system says, fills a
# volume with and without a connection, runs tasks and opens a terminal, has the
# icon in the tray shown, holds
# remote desktop sessions with the viewer from the server, has Windows' updates
# assessed and its settings changed and put back, updates the agents and the
# viewer, breaks an update and removes them again.
#
#   sudo ci/agent-test.sh BIN AGENTS AGENTS_NEXT
#
# BIN holds debug builds of outpost, tls-proxy and terminal. AGENTS and AGENTS_NEXT are
# directories from ci/agents.sh, unsigned, the second of a higher version; the
# agents in them must trust the other half of AGENT_SIGNING_KEY, a throwaway
# key. DATABASE_URL names an empty PostgreSQL database.
#
# OUTPOST_TEST_PARTS names the parts to try, such as "remote_sessions", instead of
# everything; OUTPOST_TEST_PICTURES a directory for pictures of the viewer.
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
  if [ -e "$work/session" ]; then echo "--- the viewer"; tail -n 30 "$work/session"; fi
  case "$system" in
    linux)
      journalctl --no-pager -n 40 -u outpost-agent -u outpost-remote-agent || true
      # Who signs in at the login screen, and what became of their desktop.
      if id pat > /dev/null 2>&1; then
        echo "--- the desktop"
        loginctl list-sessions --no-legend || true
        ps -u pat -o pid,args || true
        ls -la /home/pat /home/pat/.config || true
        tail -n 40 /home/pat/.xsession-errors /var/log/lightdm/lightdm.log || true
        journalctl --no-pager -n 40 _UID="$(id -u pat)" || true
      fi
      ;;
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
        /Library/LaunchDaemons/systems.quartz.outpost.remote-agent.plist
        /Library/LaunchAgents/systems.quartz.outpost.remote-desktop.plist
        /var/run/outpost-remote-agent.sock)
      ! security find-generic-password -s systems.quartz.outpost.remote-desktop \
        /Library/Keychains/System.keychain > /dev/null 2>&1 || fail "$1: a key is left in the keychain"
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
    running="$(powershell.exe -NoProfile -Command '(Get-Process outpost-*agent*, outpost-tray*).Name' | tr -d '\r')"
  else
    running="$(pgrep -f 'outpost-((remote-)?agent( worker| helper .*)?|tray( all)?)$' || true)"
  fi
  [ -z "$running" ] || fail "$1: an agent still runs: $running"
  echo "ok: $1: nothing is left"
}

# Waits until the uninstaller, which runs by itself, is through.
gone_within() {
  local began=$SECONDS
  until (expect_nothing_left "by itself") > /dev/null 2>&1; do
    [ $((SECONDS - began)) -lt "$1" ] || return 0
    sleep 1
  done
}

start_proxy() {
  "$bin/tls-proxy$suffix" "127.0.0.1:$TLS_PORT" "127.0.0.1:$PORT" \
    "$(native "$work/tls.crt")" "$(native "$work/tls.key")" &
  proxy=$!
}

# What the system says is installed, as "name|version" lines.
installed_software() {
  case "$system" in
    linux) dpkg-query -W -f '${db:Status-Status}|${Package}|${Version}\n' | sed -n 's/^installed|//p' ;;
    macos)
      local app version
      for app in /Applications/*.app /Applications/*/*.app; do
        [ -d "$app" ] || continue
        version="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' \
          "$app/Contents/Info.plist" 2>/dev/null ||
          /usr/libexec/PlistBuddy -c 'Print CFBundleVersion' "$app/Contents/Info.plist" 2>/dev/null || true)"
        echo "$(basename "$app" .app)|$version"
      done
      ;;
    windows)
      # shellcheck disable=SC2016
      powershell.exe -NoProfile -Command '
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        "", "\WOW6432Node" | ForEach-Object {
          Get-ItemProperty "HKLM:\Software$_\Microsoft\Windows\CurrentVersion\Uninstall\*" } |
        Where-Object { $_.DisplayName -and $_.SystemComponent -ne 1 -and -not $_.ParentKeyName -and
          $_.ReleaseType -notin "Update", "Hotfix", "Security Update", "ServicePack" } |
        ForEach-Object { "$($_.DisplayName)|$($_.DisplayVersion)" }'
      ;;
  esac | tr -d '\r' | sed -E 's/[[:space:]]+/ /g; s/ *\| */|/; s/ $//' | LC_ALL=C sort -u
}

# Memory in bytes and the number of threads, as the system says.
machine() {
  case "$system" in
    linux) echo "$(($(sed -n 's/^MemTotal: *\([0-9]*\) kB/\1/p' /proc/meminfo) * 1024)) $(nproc)" ;;
    macos) echo "$(sysctl -n hw.memsize) $(sysctl -n hw.logicalcpu)" ;;
    windows)
      # shellcheck disable=SC2016
      powershell.exe -NoProfile -Command '$c = Get-CimInstance Win32_ComputerSystem
        "$($c.TotalPhysicalMemory) $($c.NumberOfLogicalProcessors)"' | tr -d '\r'
      ;;
  esac
}

# The CPU time outpost-agent has used, in milliseconds, and its memory in KB.
usage() {
  local pid ticks=0 kb=0
  case "$system" in
    linux)
      for pid in $(pgrep -x outpost-agent); do
        ticks=$((ticks + $(awk '{ print $14 + $15 }' "/proc/$pid/stat")))
        # Shared pages count once.
        kb=$((kb + $(awk '/^Pss:/ { print $2 }' "/proc/$pid/smaps_rollup")))
      done
      echo "$((ticks * 1000 / $(getconf CLK_TCK))) $kb"
      ;;
    macos)
      ps -axo rss=,time=,comm= | awk '/\/outpost-agent$/ {
        kb += $1; n = split($2, t, ":"); s = 0
        for (i = 1; i <= n; i++) s = s * 60 + t[i]
        ms += s * 1000 } END { printf "%d %d\n", ms, kb }'
      ;;
    windows)
      # shellcheck disable=SC2016
      powershell.exe -NoProfile -Command '$p = Get-Process outpost-agent
        $ms = ($p | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
        $kb = ($p | Measure-Object WorkingSet64 -Sum).Sum / 1KB
        "{0:F0} {1:F0}" -f $ms, $kb' | tr -d '\r'
      ;;
  esac
}

# Kills the process that measures; its supervisor starts another.
kill_agent() {
  case "$system" in
    windows)
      # shellcheck disable=SC2016
      powershell.exe -NoProfile -Command 'Get-CimInstance Win32_Process | Where-Object {
        $_.Name -eq "outpost-agent.exe" -and $_.CommandLine -match "worker" } |
        ForEach-Object { Stop-Process -Force $_.ProcessId }'
      ;;
    *) pkill -9 -f 'outpost-agent worker$' ;;
  esac
}

# Takes 4 GB of the system volume, or gives them back.
fill() {
  case "$system" in
    linux) fallocate -l 4G /outpost-filler ;;
    macos) mkfile 4g /Users/Shared/outpost-filler ;;
    windows) MSYS_NO_PATHCONV=1 fsutil.exe file createnew 'C:\outpost-filler' 4294967296 > /dev/null ;;
  esac
}
free() {
  rm -f /outpost-filler /Users/Shared/outpost-filler /c/outpost-filler
}

# Has the site use the package $1, or with null the default.
use_package() {
  call PUT /rmm/site-packages "{\"site_ids\":[\"$site\"],\"package_id\":$1}" > /dev/null
}

# Creates a policy and a package named $1 with the checks $2, for the site, with
# tasks and terminals unless $3 is false.
assign() {
  local policy package
  policy="$(call POST /rmm/policies "$(jq -nc --arg name "$1" --argjson checks "$2" --argjson run "${3:-true}" '{ kind: "endpoint", name: $name,
    description: "", monitoring: { email: false, checks: $checks }, remote_access: true,
    scripts: $run, terminal: $run }')" |
    jq -r .id)"
  package="$(call POST /rmm/packages "$(jq -nc --arg name "$1" --arg policy "$policy" '{ name: $name,
    description: "", endpoint_policy_id: $policy, desktop_policy_id: null, server_policy_id: null }')" |
    jq .id)"
  use_package "$package"
}

# The device runs the current version of the policy named $1.
runs_policy() {
  wait_for 5 "/rmm/devices/$id" '.policy | .name == "'"$1"'" and .rmm_version == .version' \
    "the device runs the policy $1"
}

# This device's alerts of the check $2 that are $1, as the jq filter $3 on
# their list wants them.
alerts() {
  wait_for "$1" "/rmm/alerts?device_id=$id&status=$2&limit=50" \
    "[.items[] | select(.check == \"$3\")] | $4" "$5"
}

compare_inventory() {
  wait_for 90 "/rmm/devices/$id/hardware" '.hardware != null' "the inventory is there"
  call GET "/rmm/devices/$id/hardware" | jq .hardware | tee "$work/hardware.json"
  local memory threads
  read -r memory threads <<< "$(machine)"
  # What is installed is a little more than what the system has for itself.
  jq -e --argjson memory "$memory" --argjson threads "$threads" '
    .cpu_threads == $threads and .cpu_cores > 0 and (.cpu_model | length > 0)
    and .memory_bytes >= $memory * 0.99 and .memory_bytes <= $memory * 1.1
    and (.manufacturer | length > 0) and (.volumes | length > 0) and (.disks | length > 0)
    and (.adapters | length > 0) and (.system_uuid | test("^[0-9a-f-]{36}$"))' "$work/hardware.json" > /dev/null ||
    fail "the system has $memory bytes of memory and $threads threads"
  # Each section is there, or said not to be.
  local expected
  case "$system" in
    windows) expected='.not_available == [] and any(.shares[]; .kind == "ipc")
      and any(.user_accounts[]; .kind == "administrator" and .enabled != null)' ;;
    linux) expected='.not_available == [] and any(.user_accounts[]; .name == "root")' ;;
    macos) expected='(.not_available | index("tpm")) and (.user_accounts | length > 0)' ;;
  esac
  jq -e "$expected"' and ([.tpm, .graphics_cards, .peripherals, .user_accounts, .shares]
      | map(select(. != null)) | length) + (.not_available | length) == 5
    and any(.adapters[]; (.gateways | length > 0) and (.subnets | length) == (.ip_addresses | length))' \
    "$work/hardware.json" > /dev/null || fail "not everything of the inventory is there"
  installed_software > "$work/installed"
  call GET "/rmm/devices/$id/software" | jq -r '.items[] | "\(.name)|\(.version)"' | tr -d '\r' |
    LC_ALL=C sort -u > "$work/reported"
  echo "software: $(wc -l < "$work/installed") by the system, $(wc -l < "$work/reported") reported"
  # On Windows those of signed-in users are reported, too.
  LC_ALL=C comm -23 "$work/installed" "$work/reported" > "$work/missing"
  if [ "$system" != windows ]; then
    LC_ALL=C comm -13 "$work/installed" "$work/reported" >> "$work/missing"
  fi
  [ -s "$work/installed" ] && [ ! -s "$work/missing" ] || {
    head -n 20 "$work/missing"
    fail "the software differs"
  }
  echo "ok: the inventory is what the system says"
}

live_samples() {
  curl -sN --max-time 20 -b "$cookie" "$API/rmm/events" |
    jq -Rc --unbuffered 'select(startswith("data:")) | ltrimstr("data:") | fromjson |
      select(.type == "samples") | { late: (now - .samples[-1].at / 1000), samples: (.samples | length) }' \
      > "$work/live" &
  local reading=$!
  sleep 2
  call POST "/rmm/devices/$id/watch" '{"fast":false,"replay":true}'
  wait "$reading" || true
  cat "$work/live"
  # The first brings the last two minutes, the newest up to 5 seconds old.
  jq -se 'length >= 3 and (.[1:] | all(.late <= 2))' "$work/live" > /dev/null || fail "no live samples within 2 s"
  echo "ok: live samples arrive within 2 s"
}

monitoring() {
  say "what the device has"
  wait_for 30 "/rmm/devices/$id" '.policy | .package_is_default and .rmm_version == .version
    and .remote_version == .version and .remote_access' "both agents run the default policy"
  compare_inventory

  say "how it is doing, live"
  live_samples

  say "the policy of the site's package applies"
  assign "For the site" "[]"
  runs_policy "For the site"
  local volume=/ space
  if [ "$system" = windows ]; then volume=C:; fi
  wait_for 90 "/rmm/devices/$id/metrics?metric=disk&range=1h" ".series | length > 0" "a minute is stored"
  space="$(call GET "/rmm/devices/$id/metrics?metric=disk&range=1h" | jq --arg volume "$volume" '
    [.series[] | select(.label == $volume)] | (.[] | select(.kind == "total").points[-1].value) as $total |
    (.[] | select(.kind == "used").points[-1].value) as $used | ($total - $used) / 1073741824 | floor')"
  echo "$volume has $space GB free"
  [ "$space" -ge 8 ] || fail "too little is free for this test"
  assign "With checks" '[
    { "id": "0192f0c4-0000-7000-8000-000000000001", "name": "Filled", "severity": "critical", "enabled": true,
      "kind": "disk", "free": '$((space - 2))', "unit": "gigabytes", "volumes": "system", "names": [] },
    { "id": "0192f0c4-0000-7000-8000-000000000002", "name": "Away", "severity": "warning", "enabled": true,
      "kind": "offline", "minutes": 1, "devices": "all" }]'
  runs_policy "With checks"

  say "a volume that fills up, and what the agent needs meanwhile"
  local cpu_before cpu kb began=$SECONDS
  read -r cpu_before kb <<< "$(usage)"
  fill
  alerts 15 open Filled 'length == 1 and (.[0].message | contains("GB free of"))' "an alert opens"
  call GET "/rmm/alerts?device_id=$id&status=open" | jq -r '.items[].message'
  free
  sleep 100
  alerts 1 open Filled 'length == 1' "it is still open after 100 s"
  alerts 45 closed Filled 'length == 1 and .[0].close_reason == "passed"' "it closes after two minutes"
  read -r cpu kb <<< "$(usage)"
  local took=$((SECONDS - began))
  echo "outpost-agent: $((cpu - cpu_before)) ms of CPU in $took s, $((kb / 1024)) MB"
  # A hundredth of one core: 10 ms a second.
  [ $((cpu - cpu_before)) -lt $((took * 10)) ] || fail "it uses 1% of a core or more"
  [ "$kb" -lt $((40 * 1024)) ] || fail "it uses 40 MB or more"

  say "without a connection for ${OUTAGE:=210} seconds, and killed meanwhile"
  local left=$SECONDS left_at
  left_at="$(date +%s)"
  kill "$proxy"
  wait "$proxy" 2>/dev/null || true
  fill
  sleep 20
  free
  # Not as a minute turns: the last one is written by then, and what is left of
  # this one is still measured.
  while [ "$(($(date +%s) % 60))" -lt 10 ] || [ "$(($(date +%s) % 60))" -gt 35 ]; do sleep 1; done
  kill_agent
  alerts 90 open Away 'length == 1' "the server notices that it is away"
  # Only of this check: on a disk that is nearly full, one of the policy before was closed too.
  call GET "/rmm/alerts?device_id=$id&status=closed" |
    jq -e '[.items[] | select(.check == "Filled")] | length == 1' > /dev/null ||
    fail "an alert came through without a connection"
  while [ $((SECONDS - left)) -lt "$OUTAGE" ]; do sleep 1; done
  local back_at
  back_at="$(date +%s)"
  start_proxy
  online 330 "$current"
  alerts 30 closed Filled 'length == 2 and (.[0] | [.opened_at, .closed_at] |
    map(sub("\\.[0-9]+"; "") | fromdate) | all(. > '"$((left_at - 5))"' and . < '"$back_at"'))' \
    "the alert of the outage opened and closed, by its own time"
  # shellcheck disable=SC2016
  wait_for 60 "/rmm/devices/$id/metrics?metric=cpu&range=1h" '
    [.series[] | select(.kind == "average").points[].at | select(. >= '"$((left_at - 60))"')] |
    . as $at | (($at | length) > 3) and ((now - $at[-1]) < 150) and
    ([range(1; $at | length) | $at[.] - $at[. - 1]] | all(. == 60))' "every minute of the outage is there, once"
  alerts 170 closed Away 'length == 1' "the alert for being away closes"

  say "without a package of its own the site uses the default again"
  use_package null
  runs_policy "Default"
}

# Changes the database without the server's or the device's knowledge.
sql() {
  local psql
  case "$system" in
    linux) psql=psql ;;
    macos) psql=/opt/homebrew/opt/postgresql@17/bin/psql ;;
    windows) psql="$(cygpath "$PGBIN")/psql.exe" ;;
  esac
  "$psql" -X -q -v ON_ERROR_STOP=1 "$DATABASE_URL" -c "$1"
}

# Saves a task named $1 with the content $2, JSON, for this system, that may
# take $3 seconds, and prints its id.
make_task() {
  call POST /rmm/tasks "$(jq -nc --arg name "$1" --argjson content "$2" --argjson timeout "${3:-60}" \
    --arg system "$system" '{ name: $name, description: "", systems: [$system],
      timeout_seconds: $timeout, content: $content }')" | jq -r .id | tr -d '\r'
}

script() { jq -nc --arg kind "$1" --arg script "$2" '{ kind: $kind, script: $script }'; }

# Runs task $1 on the device with the parameters $2, JSON; sets `job` and `run`.
start_task() {
  job="$(call POST /rmm/jobs "$(jq -nc --arg task "$1" --arg id "$id" --argjson parameters "${2:-[]}" \
    '{ task_id: $task, target: { kind: "devices", device_ids: [$id] }, parameters: $parameters }')" |
    jq -r .id | tr -d '\r')"
  run="$(call GET "/rmm/jobs/$job/runs" | jq -r '.items[0].id' | tr -d '\r')"
}

# Waits up to $1 seconds until the run is as the jq filter $2 wants it.
until_run() { wait_for "$1" "/rmm/runs/$run" "$2" "$3"; }

printed() { call GET "/rmm/runs/$run/output" | jq -r '[.pieces[].text] | join("")' | tr -d '\r'; }

# Whether a program with the number $1 among its arguments runs.
runs_with() {
  if [ "$system" = windows ]; then
    [ -n "$(powershell.exe -NoProfile -Command "Get-CimInstance Win32_Process |
      Where-Object { \$_.Name -eq 'ping.exe' -and \$_.CommandLine -match '$1' }" | tr -d '\r')" ]
  else
    pgrep -f "sleep $1" > /dev/null
  fi
}

gone() {
  local began=$SECONDS
  while runs_with "$1"; do
    [ $((SECONDS - began)) -lt 5 ] || fail "$2: what it started still runs"
    sleep 0.5
  done
  echo "ok: $2: nothing it started is left"
}

# A task built in the Script Editor.
editor_task() {
  jq -nc --arg shell "$shell" --arg script "$1" '
    def row($id; $step): { id: $id, name: "", enabled: true, on_failure: "fail", step: $step };
    def log($id; $text): row($id; { kind: "log", text: $text });
    def first($id; $value): row($id; { kind: "if",
      condition: { join: "all", tests: [{ variable: "who", comparison: "equals", value: $value }] },
      then: [log($id + "-then"; "\($value): then")], otherwise: [log($id + "-else"; "\($value): else")] });
    { kind: "editor", document: { format: 1,
      parameters: [
        { name: "who", label: "", kind: "text", default: null, required: true, secret: false },
        { name: "token", label: "", kind: "text", default: null, required: true, secret: true }],
      rows: [
        row("run"; { kind: "run", shell: $shell, script: $script, timeout: null, retries: 0,
          save_output_to: null }),
        first("yes"; "World"), first("no"; "Nobody"),
        row("loop"; { kind: "loop", repeat: { kind: "times", times: 3 },
          rows: [log("round"; "round of @length@")] }),
        row("end"; { kind: "end_task", succeeded: false, message: "as planned for @who@" })] } }'
}

service() {
  case "$system" in
    linux) systemctl "$1" "outpost-$2" ;;
    macos)
      if [ "$1" = stop ]; then
        launchctl bootout "system/systems.quartz.outpost.$2"
      else
        launchctl bootstrap system "/Library/LaunchDaemons/systems.quartz.outpost.$2.plist"
      fi
      ;;
    windows)
      local name=OutpostAgent
      [ "$2" = agent ] || name=OutpostRemoteAgent
      powershell.exe -NoProfile -Command "$1-Service $name"
      ;;
  esac
}

# Opens a terminal and prints its address.
open_terminal() {
  call POST "/rmm/devices/$id/terminal" '{"columns":80,"rows":24}' | jq -r .address | tr -d '\r'
}

tasks() {
  local kind shell secret="s3cret-$RANDOM$RANDOM" task text again endless
  local -a kinds=(bash)
  shell=bash
  # What is started and does not end by itself, with a number to know it by.
  # shellcheck disable=SC2016
  endless='sleep NUMBER & sleep 600'
  if [ "$system" = windows ]; then
    kinds=(batch powershell)
    shell=powershell
    endless="Start-Process -NoNewWindow ping '-n NUMBER 127.0.0.1'; Start-Sleep 600"
  fi

  say "a script of each kind"
  for kind in "${kinds[@]}"; do
    # shellcheck disable=SC2016
    case "$kind" in
      bash) text='echo "hello from $OUTPOST_DEVICE_NAME"; exit 7' ;;
      batch) text=$'@echo off\r\necho hello from %OUTPOST_DEVICE_NAME%\r\nexit /b 7' ;;
      powershell) text='"hello from $env:OUTPOST_DEVICE_NAME"; exit 7' ;;
    esac
    start_task "$(make_task "Hello $kind" "$(script "$kind" "$text")")"
    until_run 20 '.status == "failed" and .exit_code == 7' "the $kind script exits with 7"
    [ "$(printed)" = "hello from $(jq -r .name "$work/facts.json" | tr -d '\r')" ] ||
      fail "it printed: $(printed)"
  done

  say "a task from the Script Editor, with a secret"
  # Variables are not put into a script, so @token@ stays.
  # shellcheck disable=SC2016
  text='echo "the token is $OUTPOST_TOKEN or @token@"; echo "::outpost set length=${#OUTPOST_TOKEN}"'
  # shellcheck disable=SC2016
  [ "$system" != windows ] ||
    text='"the token is $env:OUTPOST_TOKEN or @token@"; "::outpost set length=$($env:OUTPOST_TOKEN.Length)"'
  task="$(make_task "Edited" "$(editor_task "$text")")"
  start_task "$task" "$(jq -nc --arg token "$secret" \
    '[{ name: "who", value: "World" }, { name: "token", value: $token }]')"
  until_run 30 '.status == "failed" and (.reason | contains("as planned for World"))' "it ends as failed, with its message"
  printed | tee "$work/printed"
  text="round of ${#secret}"
  printf '%s\n' "the token is *** or @token@" "World: then" "Nobody: else" "$text" "$text" "$text" > "$work/expected"
  grep -Fxf "$work/expected" "$work/printed" | cmp - "$work/expected" || fail "it printed something else"
  call GET "/rmm/runs/$run" | jq -e '[.rows[] | select(.row_id == "round") | .rounds] == [3]' > /dev/null ||
    fail "the rows' results are not right"
  for text in "/rmm/runs/$run" "/rmm/runs/$run/output" "/rmm/jobs/$job" "/rmm/jobs?limit=50" \
    "/admin/activity-log?per_page=50"; do
    ! grep -qF "$secret" <<< "$(call GET "$text")" || fail "the secret is in $text"
  done
  ! grep -qF "$secret" "$work/server.log" || fail "the secret is in the server's log"
  echo "ok: the secret appears nowhere"

  say "one that takes too long, and one that is cancelled"
  start_task "$(make_task "Too long" "$(script "$shell" "${endless/NUMBER/4242}")" 5)"
  until_run 10 '.status == "running"' "it runs"
  until_run 20 '.status == "timed_out"' "it runs out of time"
  gone 4242 "after its timeout"
  start_task "$(make_task "Endless" "$(script "$shell" "${endless/NUMBER/4343}")")"
  until_run 10 '.status == "running"' "it runs"
  sleep 2
  runs_with 4343 || fail "it did not start what it should"
  call POST "/rmm/jobs/$job/cancel" > /dev/null
  until_run 10 '.status == "cancelled"' "it is cancelled"
  gone 4343 "after cancelling"

  say "one that waits for the device"
  text='echo ran once'
  [ "$system" != windows ] || text='"ran once"'
  task="$(make_task "Later" "$(script "$shell" "$text")")"
  service stop agent
  wait_for 30 /rmm/devices '.items[0].agents.rmm.online | not' "the agent is offline"
  start_task "$task"
  sleep 2
  until_run 1 '.status == "queued"' "it waits"
  service start agent
  until_run 30 '.status == "succeeded"' "it runs once the agent is back"
  [ "$(printed)" = "ran once" ] || fail "it printed: $(printed)"

  say "a scheduled task"
  again="$(call POST /rmm/scheduled-tasks "$(jq -nc --arg task "$task" --arg id "$id" \
    '{ task_id: $task, target: { kind: "devices", device_ids: [$id] }, time_zone: "UTC", wait_seconds: 600,
      schedule: { kind: "daily", time: (now + 75 | strftime("%H:%M")) } }')" | jq -r .id | tr -d '\r')"
  wait_for 90 "/rmm/scheduled-tasks/$again" '.last_job != null and .last_job.finished and
    (.last_job.any_failed | not) and (.next_at | sub("\\.[0-9]+"; "") | fromdate) > now + 80000' \
    "it ran, and will again tomorrow"

  say "a terminal"
  local terminal_system=unix
  [ "$system" != windows ] || terminal_system=windows
  OUTPOST_COOKIE="$cookie" "$bin/terminal$suffix" "http://127.0.0.1:$PORT" "$(open_terminal)" "$terminal_system" 4444 ||
    fail "the terminal does not work"
  gone 4444 "after the terminal's end"
  wait_for 5 "/rmm/devices/$id/terminal-sessions" '.items | length == 1 and .[0].ended_at != null' "the session is recorded"

  say "with the switches off, the agent itself says no"
  assign "Nothing runs" "[]" false
  runs_policy "Nothing runs"
  # As if the server had been taken over: it would send them now.
  sql "update rmm_policies set settings = settings || '{\"scripts\": true, \"terminal\": true}' where name = 'Nothing runs'"
  start_task "$task"
  until_run 20 '.status == "skipped" and (.reason | contains("Scripts off"))' "it does not run the task"
  OUTPOST_COOKIE="$cookie" "$bin/terminal$suffix" "http://127.0.0.1:$PORT" "$(open_terminal)" refused "Terminal off" ||
    fail "the terminal was not refused"
  use_package null
  runs_policy "Default"

  local kb
  read -r _ kb <<< "$(usage)"
  echo "outpost-agent: $((kb / 1024)) MB after all this"
  [ "$kb" -lt $((60 * 1024)) ] || fail "it uses 60 MB or more"
}

# Everything Windows' policy for its updater says, whoever wrote it.
windows_update() {
  # shellcheck disable=SC2016
  powershell.exe -NoProfile -Command '
    $top = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate"
    foreach ($path in $top, "$top\AU") {
      $key = Get-Item $path -ErrorAction SilentlyContinue
      if ($null -eq $key) { "no $path"; continue }
      "$path"
      $key.GetValueNames() | Sort-Object | ForEach-Object {
        "  $_ = $($key.GetValueKind($_)) $($key.GetValue($_))" }
    }' | tr -d '\r'
}

# Those Outpost sets, or - where there is none: whether Windows installs nothing
# by itself, how it does otherwise, whether it leaves people alone, and whether
# they are kept from its page.
outposts_settings() {
  local all name value
  all="$(windows_update)"
  for name in NoAutoUpdate AUOptions NoAutoRebootWithLoggedOnUsers SetDisableUXWUAccess; do
    value="$(sed -n "s/^  $name = DWord //p" <<< "$all")"
    echo "${value:--}"
  done | xargs
}

# Waits until these four are $1.
taken_over() {
  local began=$SECONDS now
  wait_for 60 "/rmm/devices/$id/updates" '.applied and .automation and .settings_problem == "" and .held == []' \
    "$2: Outpost has taken over"
  while now="$(outposts_settings)"; [ "$now" != "$1" ]; do
    [ $((SECONDS - began)) -lt 60 ] || fail "$2: the settings are $now, not $1"
    sleep 1
  done
  echo "ok: $2: the settings are $1"
}

# Waits until everything is as it was in $before.
given_back() {
  local began=$SECONDS now
  while now="$(windows_update)"; [ "$now" != "$before" ]; do
    if [ $((SECONDS - began)) -ge 60 ]; then
      diff <(echo "$before") <(echo "$now") >&2 || true
      fail "$1: Windows Update's settings are not what they were"
    fi
    sleep 1
  done
  echo "ok: $1: Windows Update's settings are what they were (after $((SECONDS - began)) s)"
}

# Changes the update policy, whose settings $1, a jq filter, makes of those
# that let Outpost do nothing but look. Every span is hours away, so nothing is
# downloaded, installed or restarted here.
update_policy() {
  local body
  body="$(jq -nc --arg from "$(date -d '+8 hours' +%H:%M)" --arg to "$(date -d '+9 hours' +%H:%M)" '
    { repeat: { kind: "daily" }, from: $from, to: $to } as $later |
    { kind: "server_updates", name: "Updates", description: "", updates: ({ format: 1, automation: true,
      system: { user_can_check: true, auto_update: false, auto_reboot: false },
      rules: (["security_updates", "critical_updates", "updates", "drivers", "feature_packs",
        "update_rollups", "tools", "feature_updates"] | map({ classification: ., mode: "assessment_only",
        schedule: (if . == "feature_updates" then $later else null end) })),
      download: $later, install: $later,
      reboot: { schedule: $later, skip_while_signed_in: true } } | '"$1"') }')"
  if [ -z "${updates_policy:-}" ]; then
    updates_policy="$(call POST /rmm/policies "$body" | jq -r .id | tr -d '\r')"
  else
    call PUT "/rmm/policies/$updates_policy" "$body" > /dev/null
  fi
}

# Has the package of the site patch servers by that policy, or with null not.
patch_servers() {
  local body
  body="$(jq -nc --argjson policy "$1" '{ name: "With updates", description: "", endpoint_policy_id: null,
    desktop_policy_id: null, server_policy_id: $policy }')"
  if [ -z "${updates_package:-}" ]; then
    updates_package="$(call POST /rmm/packages "$body" | jq .id | tr -d '\r')"
  else
    call PUT "/rmm/packages/$(jq -r . <<< "$updates_package" | tr -d '\r')" "$body" > /dev/null
  fi
}

# Outpost's own settings, each in turn, and every way back.
windows_settings() {
  local was elsewhere usual="1 - 1 -"
  jq -e '(.device_type | IN("server", "hypervisor"))' "$work/facts.json" > /dev/null || fail "this test is for a server"
  # The runners' images switch it off.
  powershell.exe -NoProfile -Command 'Set-Service wuauserv -StartupType Manual'
  update_policy '.automation = false'
  patch_servers "\"$updates_policy\""
  use_package "$updates_package"
  wait_for 60 "/rmm/devices/$id/updates" '.available and .applied and (.automation | not)' \
    "the device has an update policy that is off"

  for was in nothing others; do
    say "Windows Update's settings where there were $was"
    # shellcheck disable=SC2016
    powershell.exe -NoProfile -Command '
      $top = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate"
      Remove-Item -Recurse -Force $top -ErrorAction SilentlyContinue
      if ("'"$was"'" -eq "others") {
        New-Item -Force "$top\AU" | Out-Null
        Set-ItemProperty "$top\AU" NoAutoUpdate 0 -Type DWord
        Set-ItemProperty "$top\AU" AUOptions 3 -Type DWord
        Set-ItemProperty "$top\AU" ScheduledInstallDay 5 -Type DWord
        Set-ItemProperty $top SetDisableUXWUAccess 0 -Type DWord
        Set-ItemProperty $top TargetGroup "Somebody else" -Type String
      }
      exit 0'
    before="$(windows_update)"
    echo "$before"
    update_policy .
    taken_over "$usual" "as a new policy has it"
    update_policy '.system = { user_can_check: false, auto_update: true, auto_reboot: false }'
    taken_over "0 4 1 1" "Windows updates too, but never restarts, and nobody can check"
    update_policy '.system = { user_can_check: true, auto_update: true, auto_reboot: true }'
    taken_over "- - - -" "Windows may do all by itself"
    update_policy '.automation = false'
    given_back "with automation off"
    wait_for 15 "/rmm/devices/$id/updates" '(.automation | not) and .restored_at != null' "the server knows since when"
  done

  say "every way in which an update policy stops applying"
  update_policy .
  taken_over "$usual" "with automation on again"
  patch_servers null
  given_back "with the package's slot empty"
  patch_servers "\"$updates_policy\""
  taken_over "$usual" "with the slot filled"
  use_package null
  given_back "with another package for the site"
  use_package "$updates_package"
  taken_over "$usual" "with the package again"
  elsewhere="$(call POST "/companies/$company/sites" '{"name":"Branch","address_1":"2 Main St"}' | jq .id)"
  call PATCH "/rmm/devices/$id" "{\"site_id\":$elsewhere}" > /dev/null
  given_back "at another site"
  call PATCH "/rmm/devices/$id" "{\"site_id\":\"$site\"}" > /dev/null
  taken_over "$usual" "back at its site"
}

# How the update $2 of the classification $1 stands on the device, as the jq
# filter $3 on the list of its statuses wants it.
stands() {
  wait_for 60 "/rmm/updates?device_id=$id&classification=$1&limit=200" \
    "[.items[] | select(.id == \"$2\") | .status] | $3" "$4"
}

# Sorted, and with every kind of space, some titles have odd ones, as one.
titles() {
  tr -d '\r' | LC_ALL=C sed -E $'s/\xc2\xa0/ /g; s/[[:space:]]+/ /g; s/ $//' | LC_ALL=C sort -u
}

windows_assessment() {
  local one classification update kb exclusion
  say "a real assessment"
  call POST /rmm/patching/jobs "{\"action\":\"assess\",\"device_ids\":[\"$id\"]}" > /dev/null
  wait_for 1200 "/rmm/devices/$id/updates" '.orders[0].kind == "assess" and .orders[0].finished_at != null' "it is over"
  wait_for 30 "/rmm/devices/$id/updates" '.assessed_at != null and .assessment_failed_at == null and
    .orders[0].status == "succeeded" and ([.updates[]] | add) > 0' "it found something"
  call GET "/rmm/devices/$id/updates" | jq -c '{ assessed_at, restart_pending_since, updates, compliance }'
  # What Windows itself has to say, from what it found just now.
  # shellcheck disable=SC2016
  powershell.exe -NoProfile -Command '
    [Console]::OutputEncoding = [Text.Encoding]::UTF8
    $searcher = (New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher()
    $searcher.Online = $false
    $searcher.Search("(IsInstalled=0 and IsHidden=0) or IsInstalled=1").Updates |
      ForEach-Object { "$(-not $_.IsInstalled)|$($_.Title)" }' |
    titles > "$work/windows"
  call GET "/rmm/updates?device_id=$id&limit=200" |
    jq -r '.items[] | "\(if .installable then "True" else "False" end)|\(.title)"' |
    titles > "$work/reported"
  echo "updates: $(wc -l < "$work/windows") by Windows, $(wc -l < "$work/reported") reported"
  cat "$work/reported"
  LC_ALL=C comm -13 "$work/windows" "$work/reported" > "$work/invented"
  [ -s "$work/reported" ] && [ ! -s "$work/invented" ] || {
    cat "$work/windows" "$work/invented"
    fail "Windows knows nothing of some of them"
  }

  say "each mode, and an exclusion"
  one="$(call GET "/rmm/updates?device_id=$id&status=not_deployed&limit=200" |
    jq -c '[.items[] | select(.kb != null)][0] // empty' | tr -d '\r')"
  if [ -z "$one" ]; then
    echo "skipped: this machine needs no update"
    return
  fi
  read -r classification update kb <<< "$(jq -r '"\(.classification) \(.id) \(.kb)"' <<< "$one" | tr -d '\r')"
  echo "with KB$kb, of $classification"
  update_policy '(.rules[] | select(.classification == "'"$classification"'") | .mode) = "deploy"'
  stands "$classification" "$update" '. == ["pending"]' "on Deploy it is pending"
  exclusion="$(call POST /rmm/exclusions "$(jq -nc --arg id "$id" --arg kb "KB$kb" '{ name: "Not this one",
    note: "", kbs: [$kb], everywhere: false, assignments: [{ kind: "device", id: $id }] }')" | jq .id | tr -d '\r')"
  stands "$classification" "$update" '. == ["excluded"]' "with an exclusion it is excluded"
  call POST /rmm/exclusions/delete "{\"ids\":[$exclusion]}" > /dev/null
  stands "$classification" "$update" '. == ["pending"]' "without the exclusion it is pending again"
  update_policy '(.rules[] | select(.classification == "'"$classification"'") | .mode) = "do_not_deploy"'
  stands "$classification" "$update" '. == []' "on Do Not Deploy it is not listed"
  update_policy .
  stands "$classification" "$update" '. == ["not_deployed"]' "on Assessment Only it is left to a person"
}

updates() {
  if [ "$system" = windows ]; then
    windows_settings
    windows_assessment
    return
  fi
  say "patching is not available here"
  wait_for 30 "/rmm/devices/$id/updates" '.available == false and .automation == false and .assessed_at == null' \
    "the agent says so"
  local code
  code="$(curl -sS -o "$work/refused" -w '%{http_code}' -b "$cookie" -H "x-csrf-token: $csrf" \
    -H "content-type: application/json" --data "{\"action\":\"assess\",\"device_ids\":[\"$id\"]}" \
    "$API/rmm/patching/jobs")"
  [ "$code" = 422 ] || fail "it is to assess nevertheless: $code $(cat "$work/refused")"
  echo "ok: it is asked for nothing"
}

# A new token for the site.
# One session, from the click until the viewer has checked 300 pictures of the
# pattern. More for the viewer comes behind.
watch_session() {
  local link
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link | tr -d '\r')"
  "$work/outpost-viewer.exe" "$link" --headless --pattern 1280x720 --pictures 300 --seconds 60 "$@" |
    tee "$work/session" || fail "the session did not go well"
  grep -q "Checked  *0 wrong, 0 lost" "$work/session" || fail "not every picture was right"
  awk '$1 == "First" { exit !($2 < 3000) }' "$work/session" || fail "the first picture took 3 s or more"
}

# The CPU time outpost-remote-agent has used in milliseconds, its memory in KB
# that it shares with nobody, and how many helpers there are.
remote_usage() {
  # shellcheck disable=SC2016
  powershell.exe -NoProfile -Command '$p = Get-Process outpost-remote-agent
    $ms = ($p | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
    $kb = (Get-CimInstance Win32_PerfRawData_PerfProc_Process |
      Where-Object Name -like "outpost-remote-agent*" | Measure-Object WorkingSetPrivate -Sum).Sum / 1KB
    $helpers = @(Get-CimInstance Win32_Process |
      Where-Object { $_.Name -eq "outpost-remote-agent.exe" -and $_.CommandLine -match "helper" }).Count
    "{0:F0} {1:F0} {2}" -f $ms, $kb, $helpers' | tr -d '\r'
}

without_a_session() {
  local before cpu kb helpers
  read -r before kb helpers <<< "$(remote_usage)"
  sleep 20
  read -r cpu kb helpers <<< "$(remote_usage)"
  echo "outpost-remote-agent: $((cpu - before)) ms of CPU in 20 s, $((kb / 1024)) MB, $helpers helpers"
  [ "$helpers" -eq 0 ] || fail "a helper runs without a session"
  # A thousandth of one core, and what the clock of Windows cannot tell apart.
  [ $((cpu - before)) -lt 50 ] || fail "it uses the CPU without a session"
  [ "$kb" -lt $((20 * 1024)) ] || fail "it uses 20 MB or more without a session"
}

# File Explorer runs as the person signed in, the helper as the system: only
# here are both as they are on a device.
drop_on_explorer() {
  local link shown="$work/dropped here"
  mkdir "$shown"
  echo "dropped" > "$work/letter.txt"
  # shellcheck disable=SC2016
  OUTPOST_SHOWN="$(cygpath -w "$shown")" powershell.exe -NoProfile -Command '
    $shell = New-Object -ComObject Shell.Application
    $shell.MinimizeAll()
    Start-Sleep 2
    $shell.Open($env:OUTPOST_SHOWN)
    Add-Type -Name Windows -Namespace Outpost -MemberDefinition "[DllImport(`"user32.dll`")]
      public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int cx, int cy, uint how);
      [DllImport(`"user32.dll`")] public static extern int GetSystemMetrics(int which);
      [DllImport(`"user32.dll`")] public static extern IntPtr WindowFromPoint(long at);
      [DllImport(`"user32.dll`")] public static extern IntPtr GetAncestor(IntPtr window, uint which);
      [DllImport(`"user32.dll`", CharSet = CharSet.Unicode)]
      public static extern int GetClassName(IntPtr window, System.Text.StringBuilder name, int most);
      [DllImport(`"user32.dll`", CharSet = CharSet.Unicode)]
      public static extern int GetWindowText(IntPtr window, System.Text.StringBuilder text, int most);
      [DllImport(`"user32.dll`")] public static extern bool PostMessage(IntPtr window, uint what, IntPtr a, IntPtr b);"
    $width = [Outpost.Windows]::GetSystemMetrics(0)
    $height = [Outpost.Windows]::GetSystemMetrics(1)
    foreach ($i in 1..40) {
      Start-Sleep -Milliseconds 500
      # By its name: a runner calls the folder it is in by a short one, Explorer by its own.
      $window = $shell.Windows() | Where-Object {
        (Split-Path -Leaf $_.Document.Folder.Self.Path) -eq (Split-Path -Leaf $env:OUTPOST_SHOWN)
      } | Select-Object -First 1
      if ($window) { break }
    }
    if (-not $window) { throw "File Explorer shows no such window" }
    $middle = [long]($width / 2) + ([long]($height / 2) -shl 32)
    foreach ($i in 1..5) {
      # Over all of the screen and above everything, -1, so that its middle is there.
      [void][Outpost.Windows]::SetWindowPos([IntPtr]$window.HWND, [IntPtr](-1), 0, 0, $width, $height - 60, 0x40)
      Start-Sleep 2
      $there = [Outpost.Windows]::GetAncestor([Outpost.Windows]::WindowFromPoint($middle), 2)
      $class = New-Object System.Text.StringBuilder 256
      $title = New-Object System.Text.StringBuilder 256
      [void][Outpost.Windows]::GetClassName($there, $class, 256)
      [void][Outpost.Windows]::GetWindowText($there, $title, 256)
      "in the middle is a $class, the folder has $($window.HWND) and this is $there, $title"
      # The runner shows a dialog box of its own now and then: it is closed.
      if ("$class" -ne "#32770") { break }
      [void][Outpost.Windows]::PostMessage($there, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    }' ||
    fail "File Explorer did not open"
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link | tr -d '\r')"
  "$work/outpost-viewer.exe" "$link" --headless --drop "$(cygpath -w "$work/letter.txt")" --seconds 40 |
    tee "$work/session" || fail "the session did not go well"
  grep -q "Dropped onto a folder: .*dropped here (Done)" "$work/session" || fail "it is not known what is there"
  cmp "$work/letter.txt" "$shown/letter.txt" || fail "the file is not in the folder"
  # shellcheck disable=SC2016
  powershell.exe -NoProfile -Command \
    '(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }'
  wait_for 45 "/remote/devices/$id/sessions" '.items[0].ended_at != null' "it has ended"
}

# What the server has of this device's desktop: its state, and why.
desktop_is() {
  wait_for "$1" "/rmm/devices/$id" "$2" "$3"
}

# What xdotool does at the technician's own desktop, where the viewer is.
technician() { DISPLAY=:99 LC_ALL=C.UTF-8 "$@"; }

viewer_window() { technician xdotool search --onlyvisible --class outpost-viewer; }

answers() { technician xprop -root > /dev/null 2>&1; }
managed() { [[ "$(technician xprop -root _NET_SUPPORTING_WM_CHECK 2> /dev/null)" == *0x* ]]; }

types() {
  technician xdotool type --delay 40 "$1"
  technician xdotool key Return
}

# Waits until something is so: SECONDS WHAT COMMAND...
until_it() {
  local limit="$1" what="$2" began=$SECONDS
  shift 2
  until "$@"; do
    [ $((SECONDS - began)) -lt "$limit" ] || fail "not within $limit s: $what"
    sleep 0.5
  done
  echo "ok: $what (after $((SECONDS - began)) s)"
}

# Whether somebody is signed in to a desktop.
signed_in() { grep -q "$1.*seat0" < <(loginctl list-sessions --no-legend); }
nobody_there() { ! signed_in pat; }

helpers() { pgrep -cf 'outpost-remote-(agent|desktop) helper' || true; }
no_helper() { [ "$(helpers)" -eq 0 ]; }

# The technician's own desktop, and the viewer from the server.
technician_comes() {
  # It would begin anew whenever the last program leaves it, such as the one that asks.
  Xvfb :99 -screen 0 1400x900x24 -nolisten tcp -noreset > "$work/technician.log" 2>&1 &
  technicians=("$!")
  until_it 20 "the technician has a screen" answers
  DISPLAY=:99 openbox > /dev/null 2>&1 &
  technicians+=("$!")
  # It says that it is there a little before it is: one window in five that
  # opens in between is never shown.
  until_it 10 "the technician has a desktop" managed
  sleep 1
  curl -sS --fail-with-body -o "$work/outpost-viewer" "${API%/api/v1}/download/viewer/linux"
  chmod +x "$work/outpost-viewer"
}

# A session in the viewer's window, which has the keyboard then.
opens_viewer() {
  local link window
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link)"
  DISPLAY=:99 HOME="$work/home" OUTPOST_LOG=outpost_viewer=debug "$work/outpost-viewer" "$link" --seconds 90 > "$work/session" 2>&1 &
  technicians+=("$!")
  until_it 20 "the viewer's window is there" viewer_window
  window="$(viewer_window | tail -n 1)"
  technician xdotool windowactivate --sync "$window"
}

# A desktop with a login screen, as devices have one: lightdm, whose X server
# draws to nobody. The viewer is on another, with somebody who types.
remote_sessions_linux() {
  say "a device without a desktop"
  # Installing one has started it, and has it start with the device.
  systemctl disable --now lightdm > /dev/null 2>&1 || true
  rm -f /etc/systemd/system/display-manager.service
  desktop_is 30 '.remote_desktop.state == "no_desktop"' "it says that it has none"
  if ! command -v lightdm > /dev/null; then
    [ -z "${CI:-}" ] || fail "there is no lightdm"
    echo "skipped: there is no lightdm"
    return
  fi

  say "its login screen"
  # shellcheck disable=SC2016
  printf '%s\n' '#!/bin/bash' 'display=:0; auth=()' 'while [ $# -gt 0 ]; do case "$1" in' \
    ':*) display="$1" ;; -auth) auth=(-auth "$2"); shift ;; esac; shift; done' \
    'exec Xvfb "$display" "${auth[@]}" -nolisten tcp -screen 0 1280x800x24' > /usr/local/bin/outpost-test-x
  chmod +x /usr/local/bin/outpost-test-x
  mkdir -p /etc/lightdm/lightdm.conf.d
  printf '%s\n' '[LightDM]' 'logind-check-graphical=false' '[Seat:*]' 'xserver-command=/usr/local/bin/outpost-test-x' \
    'greeter-session=lightdm-gtk-greeter' 'greeter-hide-users=true' 'user-session=openbox' \
    'allow-guest=false' > /etc/lightdm/lightdm.conf.d/99-outpost-test.conf
  useradd --create-home --shell /bin/bash pat
  echo "pat:$PASSWORD" | chpasswd
  # What this person sees: a terminal that keeps what is typed, and a desktop.
  install -d -o pat -g pat /home/pat/.config /home/pat/.config/openbox /home/pat/Desktop
  # shellcheck disable=SC2016
  printf '%s\n' 'pcmanfm --desktop &' \
    'xterm -geometry 60x8+0+0 -e sh -c "cat > /home/pat/typed" &' > /home/pat/.config/openbox/autostart
  chown pat:pat /home/pat/.config/openbox/autostart
  # GitHub's image has the runner's own folders in it, for everybody.
  sed -i '/^XDG_/d' /etc/environment
  systemctl restart lightdm
  desktop_is 60 '.remote_desktop.state == "ready"' "the login screen can be shown"

  say "signing in there, in the viewer"
  local link
  technician_comes
  opens_viewer
  sleep 3
  picture "login screen"
  [ "$(ps -o user= -p "$(pgrep -f 'outpost-remote-(agent|desktop) helper [0-9]' | head -n 1)")" = lightdm ] ||
    fail "the helper is not the login screen's"
  types pat
  sleep 2
  types "$PASSWORD"
  until_it 30 "somebody is signed in" signed_in pat
  until_it 30 "their terminal is there" test -e /home/pat/typed
  sleep 3
  picture "desktop"
  types "it works"
  until_it 10 "what is typed gets there" grep -q "it works" /home/pat/typed
  [ "$(ps -o user= -p "$(pgrep -f 'outpost-remote-(agent|desktop) helper [0-9]' | head -n 1)")" = pat ] ||
    fail "the helper is not theirs"
  # The rights that a service has are not the helper's.
  grep -E '^(CapEff|CapPrm|CapInh)' "/proc/$(pgrep -f 'outpost-remote-(agent|desktop) helper [0-9]' | head -n 1)/status" |
    awk '$2 !~ /^0+$/ { exit 1 }' || fail "the helper has rights that they do not have"

  say "its screen is captured and nobody helps a killed helper"
  pkill -9 -f 'outpost-remote-(agent|desktop) helper [0-9]'
  sleep 3
  types "it goes on"
  until_it 10 "another helper takes over" grep -q "it goes on" /home/pat/typed
  kill "${technicians[-1]}"
  # A viewer that is gone all of a sudden is waited for, for 30 seconds.
  until_it 45 "no helper is left after the session" no_helper

  say "a file dropped onto the desktop"
  echo "dropped" > "$work/letter.txt"
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link)"
  HOME="$work/home" "$work/outpost-viewer" "$link" --headless --drop "$work/letter.txt" --seconds 40 |
    tee "$work/session" || fail "the session did not go well"
  cmp "$work/letter.txt" /home/pat/Desktop/letter.txt || fail "the file is not on the desktop"
  [ "$(stat -c %U:%G /home/pat/Desktop/letter.txt)" = pat:pat ] || fail "the file is not theirs"

  say "pictures, all of them"
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link)"
  HOME="$work/home" "$work/outpost-viewer" "$link" --headless --pattern 1280x720 --pictures 300 --seconds 60 |
    tee "$work/session" || fail "the session did not go well"
  grep -q "Checked  *0 wrong, 0 lost" "$work/session" || fail "not every picture was right"
  wait_for 45 "/remote/devices/$id/sessions" '.items[0].ended_at != null' "it has ended"

  asks_first

  say "without its login manager"
  systemctl stop lightdm
  desktop_is 30 '.remote_desktop.state != "ready"' "it cannot be shown any more"
  call GET "/rmm/devices/$id" | jq .remote_desktop
  kill "${technicians[@]}" 2> /dev/null || true
}

# Runs something in pat's desktop.
at_desktop() {
  local uid
  uid="$(id -u pat)"
  runuser -u pat -- env "XDG_RUNTIME_DIR=/run/user/$uid" "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus" "$@"
}

# Somebody in front of GNOME, through what it has for its own remote desktop:
# "click X Y" and "key KEYSYM". The screen is 1280 by 800.
person() {
  at_desktop python3 - "$@" << 'PYTHON'
import sys, time, dbus
name = "org.gnome.Mutter.RemoteDesktop"
bus, words = dbus.SessionBus(), sys.argv[1:]
desk = dbus.Interface(bus.get_object(name, "/org/gnome/Mutter/RemoteDesktop"), name)
session = dbus.Interface(bus.get_object(name, desk.CreateSession()), name + ".Session")
session.Start()
while words:
    if words.pop(0) == "click":
        x, y = float(words.pop(0)), float(words.pop(0))
        # From the corner below at the right: the other one opens the overview.
        session.NotifyPointerMotionRelative(5000.0, 5000.0)
        time.sleep(0.1)
        session.NotifyPointerMotionRelative(x - 1279, y - 799)
        time.sleep(0.2)
        for down in (True, False):
            session.NotifyPointerButton(dbus.Int32(272), down)
            time.sleep(0.05)
    else:
        key = dbus.UInt32(int(words.pop(0), 0))
        for down in (True, False):
            session.NotifyKeyboardKeysym(key, down)
    time.sleep(0.4)
session.Stop()
PYTHON
}

seat() { loginctl list-sessions --no-legend | awk '$4 == "seat0" { print $1; exit }'; }
active_seat() { [ "$(loginctl show-session "$(seat)" -p Active --value)" = yes ]; }

# Has somebody sign in to GNOME, with these monitors.
gnome_begins() {
  id pat > /dev/null 2>&1 || useradd --create-home --shell /bin/bash pat
  rm -f /home/pat/typed
  # shellcheck disable=SC2016
  printf '%s\n' '#!/bin/bash' 'export XDG_CURRENT_DESKTOP=GNOME' \
    'systemctl --user set-environment XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=wayland-0' \
    'systemd-run --quiet --user --unit=there --property=BindsTo=graphical-session.target \
      --property=Before=graphical-session.target sleep infinity' \
    "gnome-shell --headless --wayland $* &" \
    'until [ -S "$XDG_RUNTIME_DIR/wayland-0" ]; do sleep 0.2; done; sleep 3' \
    'WAYLAND_DISPLAY=wayland-0 gnome-terminal --maximize -- sh -c "cat > ~/typed" &' \
    'wait %1' > /usr/local/bin/outpost-test-gnome
  chmod +x /usr/local/bin/outpost-test-gnome
  systemd-run --quiet --unit=outpost-test-gnome --property=User=pat --property=PAMName=login \
    --setenv=XDG_SESSION_TYPE=wayland --setenv=XDG_SESSION_CLASS=user --setenv=XDG_SEAT=seat0 \
    --setenv=XDG_VTNR=2 /usr/local/bin/outpost-test-gnome
  until_it 30 "somebody is signed in" signed_in pat
  loginctl activate "$(seat)"
  until_it 10 "the device shows their desktop" active_seat
  until_it 40 "their terminal is there" test -e /home/pat/typed
  # It begins with an overview of all windows.
  sleep 2
  person key 0xff1b key 0xff1b
}

menu_is_seen() {
  [ "$(technician import -window root -crop 1x1+1140+500 -depth 8 rgb:- | od -An -tu1 | awk '{ print ($3 < 100) }')" = 1 ]
}

# GNOME on Wayland, as somebody has it who is signed in, but on no screen: its
# portal asks them before anything is shown.
remote_sessions_wayland() {
  [ "$system" = linux ] || return 0
  if ! command -v gnome-shell > /dev/null; then
    [ -z "${CI:-}" ] || fail "there is no gnome-shell"
    echo "skipped: there is no gnome-shell"
    return
  fi
  say "a desktop with Wayland, which is asked"
  gnome_begins --virtual-monitor 1280x800
  tray_linux
  desktop_is 45 '.remote_desktop.state == "needs_consent"' "it says that somebody is asked"

  technician_comes
  opens_viewer
  sleep 5
  picture "asked"
  # "Allow Remote Interaction", and "Share".
  person click 890 323 click 927 189
  desktop_is 30 '.remote_desktop.state == "ready"' "what they allowed is remembered"
  sleep 2
  picture "allowed"
  types "it works"
  until_it 10 "what is typed gets there" grep -q "it works" /home/pat/typed
  pgrep -f '/opt/outpost-agent/outpost-remote-desktop helper [0-9]' > /dev/null ||
    fail "the helper is not the program for desktops"
  kill "${technicians[-1]}"
  until_it 45 "no helper is left after the session" no_helper

  say "the next session, without a question"
  opens_viewer
  sleep 4
  types "nobody is asked"
  until_it 10 "what is typed gets there" grep -q "nobody is asked" /home/pat/typed
  picture "remembered"
  kill "${technicians[-1]}"
  until_it 45 "no helper is left after the session" no_helper

  say "somebody allows looking only, which is not remembered"
  find /var/lib/outpost-agent -name desktops -prune -exec rm -r {} +
  opens_viewer
  sleep 5
  person click 927 189
  sleep 3
  types "not allowed"
  picture "looking only"
  kill "${technicians[-1]}"
  until_it 45 "no helper is left after the session" no_helper
  ! grep -q "not allowed" /home/pat/typed || fail "it was typed all the same"
  [ -z "$(find /var/lib/outpost-agent -path '*desktops/*')" ] || fail "they would not be asked again"

  say "somebody says no"
  find /var/lib/outpost-agent -name desktops -prune -exec rm -r {} +
  local link
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link)"
  HOME="$work/home" "$work/outpost-viewer" "$link" --headless --seconds 40 > "$work/session" 2>&1 &
  local viewer="$!"
  sleep 6
  # "Cancel".
  person click 355 189
  wait "$viewer" || true
  cat "$work/session"
  grep -q "Somebody at the device said no" "$work/session" || fail "the technician does not know that"
  systemctl stop outpost-test-gnome

  say "a desktop with two monitors"
  loginctl terminate-user pat || true
  until_it 30 "nobody is signed in" nobody_there
  gnome_begins --virtual-monitor 1280x800 --virtual-monitor 1280x800
  opens_viewer
  sleep 5
  # As before, but each monitor is chosen.
  person click 890 323 click 526 551 click 754 551 click 922 189
  desktop_is 30 '.remote_desktop.state == "ready"' "what they allowed is remembered"
  sleep 2
  # One without a picture is as dark as a menu.
  ! menu_is_seen || fail "the second monitor's background is not seen"
  # The second one is the picture's right half, and has only a background.
  technician xdotool mousemove 1050 480 click 3
  until_it 10 "a menu that opens on the second monitor is seen" menu_is_seen
  picture "two monitors"
  kill "${technicians[-1]}"
  until_it 45 "no helper is left after the session" no_helper
  systemctl stop outpost-test-gnome
  kill "${technicians[@]}" 2> /dev/null || true
}

# What the technician sees now, for whoever looks into a failure.
picture() {
  [ -z "${OUTPOST_TEST_PICTURES:-}" ] ||
    technician import -window root "$OUTPOST_TEST_PICTURES/$1.png" || true
}

waits_again() {
  local now
  now="$(pgrep -f 'outpost-remote-agent helper wait' | head -n 1)"
  [ -n "$now" ] && [ "$now" != "$1" ]
}

# What can be tried without allowing anything in System Settings, which only a
# person can do.
remote_sessions_macos() {
  local label=systems.quartz.outpost.remote-desktop uid app="/Applications/Outpost Viewer.app"
  uid="$(stat -f %u /dev/console)"

  say "the helper that waits in the Mac's desktop"
  desktop_is 60 '.remote_desktop.state | . == "ready" or . == "needs_permission"' "it says how it stands"
  call GET "/rmm/devices/$id" | jq .remote_desktop
  grep -q "state = running" <<< "$(launchctl print "gui/$uid/$label")" || fail "it does not run in the desktop of $uid"
  [ "$(ps -o uid= -p "$(pgrep -f 'outpost-remote-agent helper wait' | head -n 1)" | xargs)" = "$uid" ] ||
    fail "it is not that person's"
  [ "$(stat -f '%Su %Lp' /var/run/outpost-remote-agent.sock)" = "root 666" ] || fail "the socket is not as it should be"

  say "it comes back when it is gone"
  local before
  before="$(pgrep -f 'outpost-remote-agent helper wait')"
  kill -9 "$before"
  until_it 30 "it runs again" waits_again "$before"
  desktop_is 60 '.remote_desktop.state | . == "ready" or . == "needs_permission"' "it is back"

  say "the viewer, from the server"
  curl -sS --fail-with-body -o "$work/viewer.dmg" "${API%/api/v1}/download/viewer/macos"
  cmp "$work/viewer.dmg" "$work/current/outpost-viewer-macos-universal.dmg" || fail "it is another viewer"
  mkdir "$work/volume"
  hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/volume" "$work/viewer.dmg"
  ditto "$work/volume/Outpost Viewer.app" "$app"
  hdiutil detach -quiet "$work/volume"
  codesign --verify --deep --strict "$app" || fail "its signature is broken"
  [ "$("$app/Contents/MacOS/outpost-viewer" --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n 1)" = "$current" ] ||
    fail "it is another version"
}

remote_sessions() {
  if [ "$system" = linux ]; then
    remote_sessions_linux
    return
  fi
  if [ "$system" = macos ]; then
    remote_sessions_macos
    return
  fi
  say "the viewer, from the server"
  curl -sS --fail-with-body -o "$work/outpost-viewer.exe" "${API%/api/v1}/download/viewer/windows"
  cmp "$work/outpost-viewer.exe" "$work/current/outpost-viewer-windows-x86_64.exe" || fail "it is another viewer"
  chmod +x "$work/outpost-viewer.exe"

  say "a session with the installed agent"
  watch_session --software
  wait_for 45 "/remote/devices/$id/sessions" '.items[0] | .ended_at != null and .bytes_to_viewer > 0 and
    (.encoder | length > 0)' "the session is on record"
  call GET "/remote/devices/$id/sessions" | jq '.items[0]'
  # Windows Server has no H.264 until Media Foundation is added.
  local made='"h264" and .lacks_h264 == ""'
  [ -f /c/Windows/System32/mfplat.dll ] || made='"tiles" and .lacks_h264 == "device"'
  wait_for 5 "/remote/devices/$id/sessions" ".items[0] | .codec == $made" "its codec is the right one"

  say "a session with a viewer that has no H.264"
  watch_session --no-h264
  wait_for 45 "/remote/devices/$id/sessions" '.items[0] | .ended_at != null and .codec == "tiles" and
    .lacks_h264 == "viewer"' "it was sent Outpost's own codec"

  say "a session in the viewer's window"
  local link
  link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link | tr -d '\r')"
  "$work/outpost-viewer.exe" "$link" --pattern 1280x720 --seconds 15 \
    --record "$(cygpath -w "$work/shown.csv")" | tee "$work/session" ||
    fail "the window did not open, or not for long"
  echo "$(wc -l < "$work/shown.csv") pictures were shown"
  [ "$(wc -l < "$work/shown.csv")" -gt 15 ] || fail "the window showed next to nothing"
  # Without a graphics adapter, as here, pictures must not pile up.
  awk '$1 == "Viewer" { exit !($6 < 400) }' "$work/session" || fail "the viewer took 400 MB or more"
  wait_for 45 "/remote/devices/$id/sessions" '.items[0].ended_at != null' "it has ended"

  say "a file dropped onto a folder's window"
  drop_on_explorer

  asks_first

  say "without a session"
  without_a_session
}

# With a question at the device that nobody answers: into Deny there is no
# session, into Allow there is one. A real mouse answers it in the agent's tests.
asks_first() {
  local viewer="$work/outpost-viewer" answer policy link
  [ "$system" != windows ] || viewer="$viewer.exe"
  for answer in deny allow; do
    say "a session that somebody at the device is asked for, and nobody answers: $answer"
    policy="$(call POST /rmm/policies "$(jq -nc --arg answer "$answer" '{ kind: "communicator", name: "Asks, then \($answer)",
      description: "", tray: { show: false, name: "{company} Help", about: true, contact: false, contact_text: "",
        links: [], session_status: true },
      sessions: { ask: "always", wait_seconds: 10, unanswered: $answer, message: "Please save.", notify_start: true,
        show_who: true, banner: true, may_end: true, notify_end: true } }')" | jq -r .id)"
    use_package "$(call POST /rmm/packages "$(jq -nc --arg policy "$policy" --arg answer "$answer" '{ name: "Asks, then \($answer)",
      description: "", endpoint_policy_id: null, desktop_policy_id: null, server_policy_id: null,
      communicator_policy_id: $policy }')" | jq .id)"
    link="$(call POST "/remote/devices/$id/sessions" '{}' | jq -r .link | tr -d '\r')"
    HOME="$work/home" "$viewer" "$link" --headless --pattern 1280x720 --pictures 30 --seconds 40 > "$work/session" || true
    cat "$work/session"
    wait_for 45 "/remote/devices/$id/sessions" '.items[0] | .ended_at != null and .asked_at != null and
      .answer == "unanswered" and .ended_by_person == false' "that nobody answered is on record"
    if [ "$answer" = deny ]; then
      grep -q "Nobody at the device answered" "$work/session" || fail "the viewer does not say why"
      ! grep -qE "^Checked +[1-9]" "$work/session" || fail "it was shown something"
    else
      grep -q "Checked  *0 wrong, 0 lost" "$work/session" || fail "there was no session"
    fi
  done
  use_package null
}

# The menu of the icon in Windows' taskbar, a line for each entry, as it is
# after a click on the icon. With $1 the entry of that name is chosen.
taskbar_menu() {
  # shellcheck disable=SC2016
  OUTPOST_CHOICE="${1:-}" powershell.exe -NoProfile -Command '
    $ErrorActionPreference = "Stop"
    Add-Type -Name Menus -Namespace Outpost -MemberDefinition "[DllImport(`"user32.dll`", CharSet = CharSet.Unicode)]
      public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string name, string title);
      [DllImport(`"user32.dll`")] public static extern bool PostMessage(IntPtr window, uint what, IntPtr a, IntPtr b);
      [DllImport(`"user32.dll`")] public static extern IntPtr SendMessage(IntPtr window, uint what, IntPtr a, IntPtr b);
      [DllImport(`"user32.dll`")] public static extern int GetMenuItemCount(IntPtr menu);
      [DllImport(`"user32.dll`")] public static extern uint GetMenuItemID(IntPtr menu, int at);
      [DllImport(`"user32.dll`", CharSet = CharSet.Unicode)]
      public static extern int GetMenuString(IntPtr menu, uint at, System.Text.StringBuilder text, int most, uint how);"
    $none = [IntPtr]::Zero
    $icon = [Outpost.Menus]::FindWindowEx($none, $none, "tray_icon_app", $null)
    if ($icon -eq $none) { throw "no window has an icon" }
    # What Windows tells it of a click with the right button.
    [void][Outpost.Menus]::PostMessage($icon, 6002, $none, [IntPtr]0x205)
    foreach ($i in 1..50) {
      Start-Sleep -Milliseconds 100
      $window = [Outpost.Menus]::FindWindowEx($none, $none, "#32768", $null)
      if ($window -ne $none) { break }
    }
    if ($window -eq $none) { throw "no menu opened" }
    $menu = [Outpost.Menus]::SendMessage($window, 0x1E1, $none, $none)
    $chosen = $null
    for ($at = 0; $at -lt [Outpost.Menus]::GetMenuItemCount($menu); $at++) {
      $text = New-Object System.Text.StringBuilder 512
      [void][Outpost.Menus]::GetMenuString($menu, $at, $text, 512, 0x400)
      "$text"
      if ($env:OUTPOST_CHOICE -and "$text" -eq $env:OUTPOST_CHOICE) { $chosen = [Outpost.Menus]::GetMenuItemID($menu, $at) }
    }
    [void][Outpost.Menus]::PostMessage($icon, 0x1F, $none, $none)
    if ($env:OUTPOST_CHOICE) {
      if ($null -eq $chosen) { throw "there is no such entry" }
      [void][Outpost.Menus]::PostMessage($icon, 0x111, [IntPtr][long]$chosen, $none)
    }' | tr -d '\r'
}

# What a tray of Linux is given: the icon's name, and its menu.
desktop_tray() {
  at_desktop timeout 40 python3 - << 'PYTHON'
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus, loop, given = dbus.SessionBus(), GLib.MainLoop(), []
watcher = "org.kde.StatusNotifierWatcher"

class Watcher(dbus.service.Object):
    @dbus.service.method(watcher, in_signature="s", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service, sender):
        given.append(sender)
        GLib.timeout_add(500, loop.quit)

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return True

name = dbus.service.BusName(watcher, bus)
shown = Watcher(bus, "/StatusNotifierWatcher")
loop.run()
item = bus.get_object(given[0], "/StatusNotifierItem")
print(item.Get("org.kde.StatusNotifierItem", "Title", dbus_interface=dbus.PROPERTIES_IFACE))
menu = bus.get_object(given[0], "/Menu")
_, (_, _, entries) = menu.GetLayout(0, -1, dbus.Array([], signature="s"), dbus_interface="com.canonical.dbusmenu")
for _, properties, _ in entries:
    print(properties.get("label", ""))
PYTHON
}

# Has the device show an icon in the tray, with the link to $1.
show_tray() {
  local policy
  policy="$(call POST /rmm/policies "$(jq -nc --arg url "$1" '{ kind: "communicator", name: "Front desk", description: "",
    tray: { show: true, name: "{company} Help", about: true, contact: true, contact_text: "Call 100",
      links: [{ label: "Portal", url: $url }], session_status: true },
    sessions: { ask: "never", wait_seconds: 30, unanswered: "deny", message: "", notify_start: false,
      show_who: true, banner: false, may_end: false, notify_end: false } }')" | jq -r .id)"
  use_package "$(call POST /rmm/packages "$(jq -nc --arg policy "$policy" '{ name: "With a tray", description: "",
    endpoint_policy_id: null, desktop_policy_id: null, server_policy_id: null, communicator_policy_id: $policy }')" | jq .id)"
}

trays_run() {
  if [ "$system" = windows ]; then
    # shellcheck disable=SC2016
    powershell.exe -NoProfile -Command 'Get-CimInstance Win32_Process -Filter "Name = `"outpost-tray.exe`"" |
      ForEach-Object { (Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User }' | tr -d '\r'
  else
    # On Linux one of root has those of everybody.
    ps -axo user=,args= | awk '$2 ~ /\/outpost-tray$/ && $3 == "" { print $1 }'
  fi
}
a_tray_runs() { [ -n "$(trays_run)" ]; }
no_tray_runs() { [ -z "$(trays_run)" ]; }

has_entries() {
  local entry
  for entry in "Acme Help" "Call 100" "Portal" "Company: Acme" "Site: Head office" "Agent version: $current" \
    "Nobody is connected"; do
    grep -q "$entry" <<< "$1" || fail "the menu lacks: $entry"
  done
}

# The icon in the tray of whoever is signed in. On Linux that needs somebody.
tray() {
  [ "$system" != linux ] || return 0
  say "the icon in the tray, which the site's Communicator policy asks for"
  no_tray_runs || fail "there is one without a policy"
  show_tray "$URL/?from-the-tray"
  until_it 60 "it runs" a_tray_runs
  [ "$(trays_run | grep -icE '^(system|root)$' || true)" -eq 0 ] || fail "it has more rights than the person"
  sleep 5
  wait_for 70 "/rmm/devices/$id" '(.policy.tray_problem // "") == ""' "nothing keeps it from being shown"
  if [ "$system" = windows ]; then
    local menu
    menu="$(taskbar_menu Portal)" || fail "its menu did not open"
    echo "$menu"
    has_entries "$menu"
    until_it 40 "the link opens in the browser" opened_from_the_tray
    # shellcheck disable=SC2016
    powershell.exe -NoProfile -Command 'Get-CimInstance Win32_Process | Where-Object {
      $_.CommandLine -like "*from-the-tray*" -and $_.ProcessId -ne $PID } |
      ForEach-Object { Stop-Process -Force -Id $_.ProcessId -ErrorAction SilentlyContinue }' || true
  fi
  use_package null
  until_it 20 "it goes with its policy" no_tray_runs
}

opened_from_the_tray() {
  # shellcheck disable=SC2016
  [ "$(powershell.exe -NoProfile -Command '@(Get-CimInstance Win32_Process | Where-Object {
    $_.CommandLine -like "*from-the-tray*" -and $_.ProcessId -ne $PID -and $_.Name -ne "rundll32.exe" }).Count' |
    tr -d '\r')" -gt 0 ]
}

# The same for somebody signed in to a Linux desktop, which has no tray itself.
tray_linux() {
  say "the icon in the tray of whoever is signed in"
  show_tray "$URL/?from-the-tray"
  until_it 30 "it runs with their rights" pat_has_a_tray
  wait_for 30 "/rmm/devices/$id" '(.policy.tray_problem // "") | contains("no tray")' "the device says that there is no tray"
  local menu
  menu="$(desktop_tray)" || fail "the desktop's tray was given nothing"
  echo "$menu"
  has_entries "$menu"
  use_package null
  until_it 20 "it goes with its policy" no_tray_runs
}
pat_has_a_tray() { [ "$(trays_run)" = pat ]; }

new_token() {
  call POST /rmm/enrollment-tokens \
    "{\"company_id\":\"$company\",\"site_id\":\"$site\"${1:-}}" > "$work/token.json"
  token="$(jq -r '.installers[0].download_url' "$work/token.json" | sed 's/.*token=//')"
}

main() {
  bin="$(cd "$1" && pwd)"
  local next broken file
  [ -n "${AGENT_SIGNING_KEY:-}" ] && [ -n "${OUTPOST_AGENT_PUBLIC_KEY:-}" ] ||
    { echo "AGENT_SIGNING_KEY and OUTPOST_AGENT_PUBLIC_KEY must be set" >&2; exit 1; }
  work="$(mktemp -d)"
  trap 'stop_server; kill ${proxy:-} 2>/dev/null || true; free' EXIT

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
  start_proxy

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
  id="$(call GET /rmm/devices | jq -r '.items[0].id')"
  "$named" install --silent
  online 5 "$current"
  [ "$(call GET /rmm/devices | jq -r '.items[0].id')" = "$id" ] || fail "it is another device now"

  local part
  for part in ${OUTPOST_TEST_PARTS:-monitoring tasks tray remote_sessions remote_sessions_wayland updates new_versions}; do "$part"; done
  say "all good"
}

# Updating the agents, and every way to remove them.
new_versions() {
  say "a service that is stopped shows as offline"
  service stop remote-agent
  wait_for 5 /rmm/devices '.items[0].agents | .rmm.online and (.remote.online | not)' \
    "the remote agent is offline"
  service start remote-agent
  online 15 "$current"

  say "update to $next"
  start_server "$work/next"
  online 90 "$next"
  if [ "$system" = windows ]; then
    say "the viewer updates itself first"
    watch_session --software
    grep -q "Updating from $current to $next" "$work/session" || fail "it did not update itself"
    cmp "$work/outpost-viewer.exe" "$work/next/outpost-viewer-windows-x86_64.exe" || fail "it is not the new viewer"
  fi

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
  if [ "$system" = windows ]; then
    # Nobody can help the uninstaller.
    taken_over "1 - 1 -" "since before the agents' updates"
    service stop agent
    service stop remote-agent
    kill "$proxy"
    wait "$proxy" 2>/dev/null || true
  fi
  "$installed" uninstall --silent
  if [ "$system" = windows ]; then
    given_back "uninstalled without its service and without a connection"
    start_proxy
  fi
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
  if [ "$system" = windows ]; then
    taken_over "1 - 1 -" "with the agents back"
    # With the command that Installed apps runs.
    powershell.exe -NoProfile -Command \
      '(Get-ItemProperty HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Outpost).QuietUninstallString' \
      > "$work/uninstall.cmd"
    MSYS_NO_PATHCONV=1 cmd.exe /d /c "$(native "$work/uninstall.cmd")"
    given_back "uninstalled from Installed apps"
    expect_nothing_left "after uninstalling from Installed apps"

    say "archived"
    new_token
    "$setup" install --silent --url "$URL" --token "$token"
    online 5 "$current"
    taken_over "1 - 1 -" "with the agents back"
    call POST "/rmm/devices/$id/archive" > /dev/null
    given_back "archived"
  fi
  "$installed" uninstall --silent
  expect_nothing_left "after uninstalling once more"

  say "uninstalled by the server's order"
  new_token
  "$setup" install --silent --url "$URL" --token "$token"
  wait_for 15 /rmm/devices '.items | length == 1 and .[0].agents.rmm.online and .[0].agents.remote.online' \
    "the agents are back"
  id="$(call GET /rmm/devices | jq -r '.items[0].id')"
  if [ "$system" = windows ]; then taken_over "1 - 1 -" "with the agents back"; fi
  # One that is offline gets the order when it connects.
  service stop agent
  wait_for 10 /rmm/devices '.items[0].agents.rmm.online | not' "the agent is offline"
  call POST /rmm/devices/uninstall "{\"device_ids\":[\"$id\"]}" > /dev/null
  wait_for 5 "/rmm/devices/$id" '.uninstall.state == "pending"' "the order waits"
  service start agent
  wait_for 60 "/rmm/devices/$id" '.archived_at != null and (.archive_reason | startswith("Uninstalled by "))' \
    "the server has let go of it"
  if [ "$system" = windows ]; then given_back "uninstalled by the server's order"; fi
  gone_within 60
  expect_nothing_left "after the server's order"
}

main "$@"
