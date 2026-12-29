#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Runs simulated agents against a server it starts, and fails if the server
# misses a target (docs/M1.md, section 10, docs/M2.md, section 9, docs/M3.md,
# section 10, docs/M4.md, section 12, and docs/R0.md, section 11).
#
#   ci/load-test.sh BIN [AGENTS] [SECONDS] [MINUTES]
#   ci/load-test.sh BIN tasks [AGENTS]
#   ci/load-test.sh BIN updates [AGENTS]
#   ci/load-test.sh BIN remote [AGENTS] [SECONDS]
#
# BIN holds outpost and load-test. DATABASE_URL names an empty database.

set -euo pipefail

bin="$1"
port=18091
work="$(mktemp -d)"
server=""
test=""
cleanup() {
  kill ${test:+"$test"} ${server:+"$server"} 2>/dev/null || true
  wait 2>/dev/null || true
  rm -r "$work"
}
trap cleanup EXIT

native() {
  if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi
}

# One for each agent, in both programs.
ulimit -n 8192 2>/dev/null || true

head -c 32 /dev/urandom | base64 > "$work/master.key"
chmod 600 "$work/master.key"
OUTPOST_MASTER_KEY_FILE="$(native "$work/master.key")"
OUTPOST_DATA_DIR="$(native "$work")"
export OUTPOST_MASTER_KEY_FILE OUTPOST_DATA_DIR OUTPOST_DATABASE_URL="$DATABASE_URL"
export OUTPOST_LISTEN="127.0.0.1:$port" OUTPOST_PASSWORD="correct horse battery staple"

"$bin/outpost" migrate
echo "$OUTPOST_PASSWORD" |
  "$bin/outpost" admin create --email admin@example.com --first-name Admin --last-name ""
start_server() {
  "$bin/outpost" serve >> "$work/server.log" 2>&1 &
  server=$!
  echo "$server" > "$work/pid"
  local _
  for _ in $(seq 100); do
    if curl -fs "http://127.0.0.1:$port/api/v1/health" > /dev/null; then break; fi
    sleep 0.2
  done
}
start_server

OUTPOST_PID_FILE="$(native "$work/pid")" OUTPOST_RESTART_FILE="$(native "$work/restart")" \
  "$bin/load-test" "http://127.0.0.1:$port" admin@example.com "${@:2}" &
test=$!
while kill -0 "$test" 2>/dev/null; do
  if [ -e "$work/restart" ]; then
    kill -9 "$server"
    wait "$server" 2>/dev/null || true
    start_server
    rm "$work/restart"
  fi
  sleep 0.2
done
if ! wait "$test"; then
  tail -n 30 "$work/server.log" >&2
  exit 1
fi
