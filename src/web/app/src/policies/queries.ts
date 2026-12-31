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
export type UpdatePolicy = Extract<PolicyView, { kind: "desktop_updates" | "server_updates" }>;
export type CommunicatorPolicy = Extract<PolicyView, { kind: "communicator" }>;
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

/** Gives a Communicator policy an icon of its own, or with `null` Outpost's. */
export async function saveIcon(id: string, icon: Blob | null): Promise<PolicyView> {
  const params = { params: { path: { id } } };
  if (icon === null) return unwrap(await api.DELETE("/api/v1/rmm/policies/{id}/icon", params));
  return unwrap(
    await api.PUT("/api/v1/rmm/policies/{id}/icon", {
      ...params,
      // The picture goes as it is, not as JSON.
      body: icon as unknown as number[],
      bodySerializer: (body: unknown) => body as Blob,
      headers: { "Content-Type": icon.type },
    }),
  );
}

/** Gives one policy the icon of another. */
export async function copyIcon(from: PolicyView, to: PolicyView): Promise<void> {
  if (from.icon_url === null) return;
  const { data } = await api.GET("/api/v1/rmm/policies/{id}/icon", {
    params: { path: { id: from.id } },
    parseAs: "blob",
  });
  if (data !== undefined) await saveIcon(to.id, data);
}

export function useSetPolicyIcon() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: ({ id, icon }: { id: string; icon: Blob | null }) => saveIcon(id, icon),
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
