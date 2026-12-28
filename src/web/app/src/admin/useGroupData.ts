// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQueries } from "@tanstack/react-query";
import { groupsQueryOptions } from "./groupsQueries";
import { companiesQueryOptions } from "./companiesQuery";
import { usersQueryOptions } from "./users";

/** Groups with the users and companies they refer to. */
export function useGroupData() {
  return useQueries({
    queries: [groupsQueryOptions, usersQueryOptions, companiesQueryOptions],
    combine: ([groups, users, companies]) => ({
      isPending: groups.isPending || users.isPending || companies.isPending,
      error: groups.error ?? users.error ?? companies.error,
      data:
        groups.data !== undefined && users.data !== undefined && companies.data !== undefined
          ? { groups: groups.data, users: users.data, companies: companies.data }
          : undefined,
    }),
  });
}
