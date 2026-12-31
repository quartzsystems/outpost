// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// A company with devices, for tests.

import type { Schemas } from "../api/client";
import { company } from "./render";

export type Device = Schemas["DeviceView"];

export const ACME = company("0192f0c4-0000-7000-8000-0000000000a1", "Acme Corp");
export const OFFICE = {
  id: "0192f0c4-0000-7000-8000-0000000000b1",
  name: "Office",
};
export const DEPOT = {
  id: "0192f0c4-0000-7000-8000-0000000000b2",
  name: "Depot",
};

export const site = (s: typeof OFFICE) => ({
  ...s,
  address_1: "1 Main St",
  is_primary: false,
  device_count: 1,
});

export function device(n: number, name: string, over: Partial<Device> = {}): Device {
  return {
    id: `0192f0c4-0000-7000-8000-0000000000d${String(n)}`,
    short_id: 200000000 + n,
    name,
    friendly_name: name,
    company: { id: ACME.id, short_id: ACME.short_id, name: ACME.name },
    site: OFFICE,
    os_family: "windows",
    os_name: "Windows 11 Pro",
    os_version: "10.0.26100",
    arch: "x86_64",
    device_type: "desktop",
    is_virtual: false,
    last_user: "grace",
    last_restart: "2026-03-04T05:06:00Z",
    agents: {
      rmm: {
        online: false,
        version: "0.2.0",
        first_seen_at: "2026-03-01T00:00:00Z",
        last_seen_at: "2026-03-04T05:06:00Z",
      },
      remote: {
        online: false,
        version: null,
        first_seen_at: null,
        last_seen_at: null,
      },
    },
    remote_desktop: { state: "ready", can_begin: true, note: null },
    remote_user: null,
    last_ip: "203.0.113.7",
    clock_offset: 0,
    patching: {
      available: true,
      installed: 0,
      pending: 0,
      missing: 0,
      compliance: null,
      restart_pending_since: null,
      assessed_at: null,
    },
    policy: {
      id: "019b6500-0000-7000-8000-000000000000",
      short_id: 100000001,
      name: "Default",
      version: 1,
      updates: null,
      communicator: null,
      tray_problem: "",
      package: {
        id: "019b6500-0000-7000-8000-000000000010",
        short_id: 100000010,
        name: "Default",
      },
      package_is_default: true,
      rmm_version: 1,
      remote_version: 1,
      remote_access: true,
      terminal: true,
    },
    alerts: { open: 0, worst: null },
    created_at: "2026-03-01T00:00:00Z",
    updated_at: "2026-03-01T00:00:00Z",
    archived_at: null,
    archive_reason: null,
    uninstall: null,
    ...over,
  };
}
