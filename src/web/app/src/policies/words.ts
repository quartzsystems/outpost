// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Policies and their checks in words.

import type { CheckView, PolicyKind } from "./queries";

export type CheckKind = CheckView["kind"];

export const CHECK_KINDS: readonly { value: CheckKind; label: string }[] = [
  { value: "cpu", label: "CPU" },
  { value: "memory", label: "Memory" },
  { value: "disk", label: "Disk Space" },
  { value: "service", label: "Service" },
  { value: "offline", label: "Offline" },
  { value: "updates_missing", label: "Updates Missing" },
  { value: "restart_pending", label: "Restart Pending" },
];

export function kindLabel(kind: CheckKind): string {
  return CHECK_KINDS.find((k) => k.value === kind)?.label ?? kind;
}

const DEVICES = {
  all: "Any device",
  desktops: "A desktop",
  servers: "A server",
} as const;

function minutes(n: number): string {
  return n === 1 ? "1 minute" : `${String(n)} minutes`;
}

function days(n: number): string {
  return n === 1 ? "1 day" : `${String(n)} days`;
}

/** When a check fails: "Above 90% for 15 minutes". */
export function describeCheck(c: CheckView): string {
  switch (c.kind) {
    case "cpu":
    case "memory":
      return `Above ${String(c.percent)}% for ${minutes(c.minutes)}`;
    case "disk": {
      const volumes = {
        all: "Any volume",
        system: "The system volume",
        named: (c.names ?? []).join(", "),
      }[c.volumes];
      return `${volumes} under ${String(c.free)}${c.unit === "percent" ? "%" : " GB"} free`;
    }
    case "service": {
      const names = [
        c.windows === null ? null : `${c.windows} (Windows)`,
        c.linux === null ? null : `${c.linux} (Linux)`,
      ].filter((n) => n !== null);
      return `${names.join(" or ")} not running for 2 minutes`;
    }
    case "offline":
      return `${DEVICES[c.devices]} not connected for ${minutes(c.minutes)}`;
    case "updates_missing":
      return `An update missing for ${days(c.days)}`;
    case "restart_pending":
      return `A restart pending for ${days(c.days)}`;
  }
}

/** The kinds of policy, in the order people see them. */
export const POLICY_KINDS: readonly { value: PolicyKind; label: string; about: string }[] = [
  {
    value: "endpoint",
    label: "Endpoint",
    about: "What Outpost checks on a device and which features it has. For every device.",
  },
  {
    value: "desktop_updates",
    label: "Desktop Updates",
    about: "How devices of the type Desktop are kept up to date. For Windows.",
  },
  {
    value: "server_updates",
    label: "Server Updates",
    about: "How devices of the type Server are kept up to date. For Windows.",
  },
];

/** A new id for a check. `randomUUID` is missing where the page is not served
 * over HTTPS, so this makes its own. */
export function newId(): string {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = ((b[6] ?? 0) & 0x0f) | 0x40;
  b[8] = ((b[8] ?? 0) & 0x3f) | 0x80;
  const hex = [...b].map((v) => v.toString(16).padStart(2, "0")).join("");
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}
