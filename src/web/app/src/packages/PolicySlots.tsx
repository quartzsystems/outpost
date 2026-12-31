// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Select, Stack } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { policiesQueryOptions, type PolicyKind } from "../policies/queries";
import type { SavePackage } from "./queries";

export type Slots = Pick<
  SavePackage,
  "endpoint_policy_id" | "desktop_policy_id" | "server_policy_id" | "communicator_policy_id"
>;

const SLOTS: readonly { key: keyof Slots; kind: PolicyKind; label: string; empty: string }[] = [
  {
    key: "endpoint_policy_id",
    kind: "endpoint",
    label: "Endpoint Policy",
    empty: "The default Endpoint policy",
  },
  {
    key: "desktop_policy_id",
    kind: "desktop_updates",
    label: "Desktop Updates Policy",
    empty: "None: desktops are not patched",
  },
  {
    key: "server_policy_id",
    kind: "server_updates",
    label: "Server Updates Policy",
    empty: "None: servers are not patched",
  },
  {
    key: "communicator_policy_id",
    kind: "communicator",
    label: "Communicator Policy",
    empty: "None: devices show nothing and ask nothing",
  },
];

const EMPTY = "empty";

/** The policy of each kind that a package holds. */
export function PolicySlots({
  value,
  onChange,
  disabled = false,
}: {
  value: Slots;
  onChange: (key: keyof Slots, policy: string | null) => void;
  disabled?: boolean;
}) {
  const policies = useQuery(policiesQueryOptions);
  return (
    <Stack gap="sm">
      {SLOTS.map((slot) => (
        <Select
          key={slot.key}
          label={slot.label}
          allowDeselect={false}
          disabled={disabled || policies.data === undefined}
          error={policies.error?.message}
          data={[
            { value: EMPTY, label: slot.empty },
            ...(policies.data ?? [])
              .filter((p) => p.kind === slot.kind)
              .map((p) => ({ value: p.id, label: p.name })),
          ]}
          value={value[slot.key] ?? EMPTY}
          onChange={(v) => {
            onChange(slot.key, v === EMPTY ? null : v);
          }}
        />
      ))}
    </Stack>
  );
}
