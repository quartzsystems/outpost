// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Select } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useCan } from "../auth/guards";
import {
  policiesQueryOptions,
  useAssignPolicy,
  type AssignTarget,
  type InheritedPolicy,
} from "./queries";

/** What stands for no policy of its own. */
export const INHERIT = "inherit";

/** A policy's name, leading to its page. */
export function PolicyLink({ policy }: { policy: Pick<InheritedPolicy, "short_id" | "name"> }) {
  return (
    <Anchor
      size="sm"
      renderRoot={(props) => (
        <Link to="/policies/$shortId" params={{ shortId: String(policy.short_id) }} {...props} />
      )}
    >
      {policy.name}
    </Anchor>
  );
}

/**
 * The policy a company, site or device has, and for who may assign policies a
 * choice of another or to inherit.
 */
export function PolicyPicker({
  target,
  policy,
  label,
  disabled = false,
}: {
  target: Extract<AssignTarget, { id: string }>;
  policy: InheritedPolicy;
  label: string;
  disabled?: boolean;
}) {
  const canAssign = useCan("policies.manage") && !disabled;
  const policies = useQuery({ ...policiesQueryOptions, enabled: canAssign });
  const assign = useAssignPolicy();
  if (!canAssign) return <PolicyLink policy={policy} />;

  const own = policy.source === target.kind;
  // The choice follows a click at once; the server's answer comes after.
  const current = assign.isPending
    ? (assign.variables.policy ?? INHERIT)
    : own
      ? policy.id
      : INHERIT;
  const known = policies.data ?? (own ? [policy] : []);
  return (
    <Select
      size="xs"
      maw="20rem"
      aria-label={label}
      data={[
        { value: INHERIT, label: own ? "Inherit" : `Inherit (${policy.name})` },
        ...known.map((p) => ({ value: p.id, label: p.name })),
      ]}
      value={current}
      allowDeselect={false}
      disabled={assign.isPending}
      error={assign.error?.message}
      onChange={(v) => {
        if (v !== null && v !== current) {
          assign.mutate({ target, policy: v === INHERIT ? null : v });
        }
      }}
    />
  );
}
