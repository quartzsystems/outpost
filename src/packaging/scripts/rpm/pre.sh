# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# RPM %pre. Creates the outpost system user before files are installed.

if ! getent group outpost >/dev/null 2>&1; then
  groupadd --system outpost
fi
if ! getent passwd outpost >/dev/null 2>&1; then
  useradd --system --gid outpost --home-dir /var/lib/outpost --no-create-home \
    --shell /usr/sbin/nologin --comment "Outpost RMM platform" outpost
fi
