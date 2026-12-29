// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

/** Updates that no policy installs on the devices it is assigned to. */
export type Exclusion = Schemas["ExclusionView"];
export type SaveExclusion = Schemas["SaveExclusion"];
export type Assignment = Schemas["AssignmentView"];
export type AssignmentKind = Schemas["AssignmentKind"];

/** Those assigned to anything the user can access. */
export const exclusionsQueryOptions = queryOptions({
  queryKey: queryKeys.exclusions,
  queryFn: async () => unwrap(await api.GET("/api/v1/rmm/exclusions")).items,
});

function useReload() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.exclusions }),
      queryClient.invalidateQueries({ queryKey: queryKeys.updates }),
      queryClient.invalidateQueries({ queryKey: queryKeys.deviceGroupUsers }),
    ]);
}

/** Creates an exclusion, or saves the one with `id`. */
export function useSaveExclusion() {
  const onSuccess = useReload();
  return useMutation({
    mutationFn: async ({ id, body }: { id?: string | undefined; body: SaveExclusion }) =>
      unwrap(
        id === undefined
          ? await api.POST("/api/v1/rmm/exclusions", { body })
          : await api.PUT("/api/v1/rmm/exclusions/{id}", { params: { path: { id } }, body }),
      ),
    onSuccess,
  });
}

export function useDeleteExclusions() {
  const onSuccess = useReload();
  return useMutation({
    mutationFn: async (ids: string[]) => {
      const { error, response } = await api.POST("/api/v1/rmm/exclusions/delete", {
        body: { ids },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}
