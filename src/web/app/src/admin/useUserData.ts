// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQueries } from "@tanstack/react-query";
import { groupsQueryOptions } from "./groupsQueries";
import { companiesQueryOptions } from "./companiesQuery";
import { rolesQueryOptions } from "./rolesQueries";
import { usersQueryOptions } from "./users";

/** Users with the roles, groups and companies they refer to. */
export function useUserData() {
  return useQueries({
    queries: [usersQueryOptions, rolesQueryOptions, groupsQueryOptions, companiesQueryOptions],
    combine: ([users, roles, groups, companies]) => ({
      isPending: users.isPending || roles.isPending || groups.isPending || companies.isPending,
      error: users.error ?? roles.error ?? groups.error ?? companies.error,
      data:
        users.data !== undefined &&
        roles.data !== undefined &&
        groups.data !== undefined &&
        companies.data !== undefined
          ? {
              users: users.data,
              roles: roles.data,
              groups: groups.data,
              companies: companies.data,
            }
          : undefined,
    }),
  });
}
