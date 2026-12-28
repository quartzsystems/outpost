// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the page itself, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { groupQueryOptions } from "./queries";

/** The group of the page being shown, from the address. */
export function useCurrentGroup() {
  const { shortId } = useParams({ strict: false });
  return useQuery(groupQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a group: its name. */
export function GroupCrumb(): string {
  return useCurrentGroup().data?.name ?? "Group";
}
