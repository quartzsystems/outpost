// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the page itself, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { policyQueryOptions } from "./queries";

/** The policy of the page being shown, from the address. */
export function useCurrentPolicy() {
  const { shortId } = useParams({ strict: false });
  return useQuery(policyQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a policy: its name. */
export function PolicyCrumb(): string {
  return useCurrentPolicy().data?.name ?? "Policy";
}
