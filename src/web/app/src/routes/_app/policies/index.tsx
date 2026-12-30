// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { PoliciesPage } from "../../../policies/PoliciesPage";
import type { PolicyKind } from "../../../policies/queries";
import { POLICY_KINDS } from "../../../policies/words";

export const Route = createFileRoute("/_app/policies/")({
  /** Which type is shown; every type if not given. */
  validateSearch: (search: Record<string, unknown>): { kind?: PolicyKind } => ({
    kind: POLICY_KINDS.find((k) => k.value === search.kind)?.value,
  }),
  component: PoliciesPage,
});
