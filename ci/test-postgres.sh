#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Starts PostgreSQL on a CI runner, of whichever system, with an empty database
# at postgres://outpost:outpost@127.0.0.1:5432/outpost. Service containers
# exist on Linux runners only, so the tests on all three use this. Some make
# databases of their own.

set -euo pipefail

case "$(uname -s)" in
  Linux)
    sudo systemctl start postgresql
    admin() { sudo -u postgres psql -X -v ON_ERROR_STOP=1 "$@"; }
    ;;
  Darwin)
    brew install --quiet postgresql@17
    brew services start postgresql@17
    psql="$(brew --prefix postgresql@17)/bin/psql"
    admin() { "$psql" -X -v ON_ERROR_STOP=1 -h 127.0.0.1 -d postgres "$@"; }
    ;;
  *)
    powershell.exe -NoProfile -Command \
      'Get-Service postgresql* | Set-Service -StartupType Manual -PassThru | Start-Service'
    # The runner image's own password for its superuser.
    admin() { PGPASSWORD=root "$(cygpath "$PGBIN")/psql.exe" -X -v ON_ERROR_STOP=1 -h 127.0.0.1 -U postgres "$@"; }
    ;;
esac

for _ in $(seq 60); do
  if admin -c 'select 1' > /dev/null 2>&1; then break; fi
  sleep 0.5
done
admin -c "create role outpost login createdb password 'outpost'"
admin -c "create database outpost owner outpost"
admin -At -c "select version()"
