// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type PolicyView = Schemas["PolicyView"];
export type SavePolicy = Schemas["SavePolicy"];
export type PolicyKind = PolicyView["kind"];
export type EndpointPolicy = Extract<PolicyView, { kind: "endpoint" }>;
export type UpdatePolicy = Exclude<PolicyView, { kind: "endpoint" }>;
export type UpdateSettings = Schemas["UpdateSettings"];
export type UpdateSchedule = Schemas["UpdateSchedule"];
export type UpdateRule = Schemas["UpdateRule"];
export type CheckView = Schemas["CheckView"];

export const policiesQueryOptions = queryOptions({
  queryKey: queryKeys.policies,
  queryFn: async () => unwrap(await api.GET("/api/v1/rmm/policies")).items,
});

/** One policy, by short id. */
export const policyQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.policyDetails, shortId],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/policies/{id}", {
          params: { path: { id: shortId } },
        }),
      ),
  });

/** After any change: policies, the packages that name them, and what each device shows. */
export function useReloadPolicies() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.policies }),
      queryClient.invalidateQueries({ queryKey: queryKeys.packages }),
      queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
    ]);
}

/** Creates a policy, or saves the one with `id`. */
export function useSavePolicy() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: async ({ id, body }: { id?: string; body: SavePolicy }): Promise<PolicyView> =>
      unwrap(
        id === undefined
          ? await api.POST("/api/v1/rmm/policies", { body })
          : await api.PUT("/api/v1/rmm/policies/{id}", {
              params: { path: { id } },
              body,
            }),
      ),
    onSuccess,
  });
}

export function useDeletePolicy() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.DELETE("/api/v1/rmm/policies/{id}", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    // Only the list: the page of the one that is gone is still being left.
    onSuccess: () =>
      queryClient.invalidateQueries({
        queryKey: queryKeys.policies,
        exact: true,
      }),
  });
}

export function useSetDefaultPolicy() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.POST("/api/v1/rmm/policies/{id}/default", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}
