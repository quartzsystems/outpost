// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { DeviceView } from "./queries";

const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** Date and time in the user's format, or null for none. */
export function dateTime(iso: string | null | undefined): string | null {
  return iso == null ? null : DATE.format(new Date(iso));
}

/** "Desktop", "Server (Virtual)". */
export function deviceType(d: DeviceView): string {
  const type = d.device_type === "server" ? "Server" : "Desktop";
  return d.is_virtual ? `${type} (Virtual)` : type;
}

/** Its system's name and version. */
export function osText(d: DeviceView): string {
  return [d.os_name, d.os_version].filter((s) => s !== "").join(" ");
}

type AgentStatus = DeviceView["agents"]["rmm"];

/** "Online", "Offline, last seen Mar 4, 2026, 5:06 AM". */
export function statusText(agent: AgentStatus): string {
  if (agent.online) return "Online";
  const seen = dateTime(agent.last_seen_at);
  return seen === null ? "Offline, never seen" : `Offline, last seen ${seen}`;
}
