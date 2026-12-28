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
export type CheckView = Schemas["CheckView"];
export type PolicySource = Schemas["PolicySourceView"];
export type InheritedPolicy = Schemas["InheritedPolicyView"];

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

/** Where a policy is assigned. */
export const assignmentsQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.policyAssignments, id],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/policies/{id}/assignments", {
          params: { path: { id } },
        }),
      ).items,
  });

/** The policy of a company and of each of its sites. */
export const companyPoliciesQueryOptions = (company: string) =>
  queryOptions({
    queryKey: [...queryKeys.companyPolicies, company],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/companies/{id}/policies", {
          params: { path: { id: company } },
        }),
      ),
  });

/** After any change: policies, their use, and the policy each device shows. */
function useReload() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.policies }),
      queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
    ]);
}

/** Creates a policy, or saves the one with `id`. */
export function useSavePolicy() {
  const onSuccess = useReload();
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
  const onSuccess = useReload();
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

export type AssignTarget =
  { kind: "company" | "site" | "device"; id: string } | { kind: "devices"; ids: string[] };

/** Gives something a policy of its own, or with null lets it inherit. */
export function useAssignPolicy() {
  const onSuccess = useReload();
  return useMutation({
    mutationFn: async ({ target, policy }: { target: AssignTarget; policy: string | null }) => {
      const { error, response } = await assign(target, policy);
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}

function assign(target: AssignTarget, policy: string | null) {
  const body = { policy_id: policy };
  switch (target.kind) {
    case "devices":
      return api.POST("/api/v1/rmm/devices/policy", {
        body: { ...body, device_ids: target.ids },
      });
    case "company":
      return api.PUT("/api/v1/rmm/companies/{id}/policy", {
        params: { path: { id: target.id } },
        body,
      });
    case "site":
      return api.PUT("/api/v1/rmm/sites/{id}/policy", {
        params: { path: { id: target.id } },
        body,
      });
    case "device":
      return api.PUT("/api/v1/rmm/devices/{id}/policy", {
        params: { path: { id: target.id } },
        body,
      });
  }
}
