# Outpost

Centralized IT Remote Monitoring & Management

Outpost is a self-hosted RMM platform for managed service providers and internal IT
teams. It keeps watch over the computers and servers you look after: what they are,
whether they are healthy, and what needs attention, with scripts, patching and
remote desktop to act on it from one place.

It runs on your own server as a single service backed by PostgreSQL, and installs from
a native package on Debian, Ubuntu, RHEL, AlmaLinux and Rocky Linux (x86_64). Agents
run on Windows, macOS and Linux, the remote desktop viewer on Windows and Linux.

Outpost is in early development. Patching covers Windows so far, and remote desktop shows
Windows and Linux devices; macOS is built and tested, but not switched on yet.

## Install

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/install.sh | sudo bash
```

On a fresh install it also sets up PostgreSQL on the same machine and starts Outpost;
[docs/INSTALL.md](docs/INSTALL.md) explains how to use an existing database instead.

Run the same command again at any time to update to the latest release. Your
configuration and data are kept.

## Uninstall

Remove Outpost and keep its configuration and data:

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/uninstall.sh | sudo bash
```

Remove Outpost and delete its configuration, encryption key and database. This cannot
be undone:

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/uninstall.sh | sudo bash -s -- --delete-data
```

## License

Copyright (C) 2026 Quartz Systems. Outpost is released under the
[MIT license](LICENSE).
