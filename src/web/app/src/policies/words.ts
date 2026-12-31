// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Policies in words.

import type { PolicyKind } from "./queries";

/** The kinds of policy, in the order people see them. */
export const POLICY_KINDS: readonly { value: PolicyKind; label: string; about: string }[] = [
  {
    value: "endpoint",
    label: "Endpoint",
    about: "Which features a device has. For every device.",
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
  {
    value: "communicator",
    label: "Communicator",
    about:
      "The icon in the tray, and what the person at a device is asked and shown in a remote session.",
  },
];

export const policyKindLabel = (kind: PolicyKind) =>
  POLICY_KINDS.find((k) => k.value === kind)?.label ?? kind;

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
