#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Runs a command on a desktop of its own: an X server without a display, with a
# window manager and a sound server that plays to nobody. What the tests do with
# the mouse, the keyboard, the clipboard and the sound there is nobody's.
#
#   ci/desktop.sh COMMAND...
#
# Needs xvfb, openbox, dbus, pulseaudio and xprop (x11-utils).

set -euo pipefail

: "${SCREEN:=1280x800x24}"

if [ -z "${OUTPOST_DESKTOP:-}" ]; then
  export OUTPOST_DESKTOP=1
  exec dbus-run-session -- "$0" "$@"
fi

runtime=$(mktemp -d)
chmod 700 "$runtime"
export XDG_RUNTIME_DIR=$runtime
unset WAYLAND_DISPLAY PULSE_SERVER
pids=()
end() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$runtime"
}
trap end EXIT

exec 3>"$runtime/display"
Xvfb -displayfd 3 -screen 0 "$SCREEN" -nolisten tcp >"$runtime/xvfb.log" 2>&1 &
pids+=($!)
for _ in $(seq 100); do
  [ -s "$runtime/display" ] && break
  sleep 0.1
done
number=$(tr -d '[:space:]' <"$runtime/display")
[ -n "$number" ] || { cat "$runtime/xvfb.log" >&2; exit 1; }
export DISPLAY=:$number

openbox >"$runtime/openbox.log" 2>&1 &
pids+=($!)
# Until it is there it may still take the keyboard from a window.
for _ in $(seq 100); do
  [[ "$(xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null || true)" == *0x* ]] && break
  sleep 0.1
done
# It says so a little before it is, and loses windows that open in between.
sleep 1
pulseaudio --daemonize=no --exit-idle-time=-1 --disallow-exit --use-pid-file=no \
  -n -L "module-null-sink sink_name=nobody" -L module-native-protocol-unix \
  >"$runtime/pulseaudio.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do
  [ -S "$runtime/pulse/native" ] && break
  sleep 0.1
done

export OUTPOST_TEST_INPUT=1
"$@"
