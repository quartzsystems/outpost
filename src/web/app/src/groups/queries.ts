// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Groups of devices. Groups of users are in admin/.

import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQueryClient,
} from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";
import { useAllCompanies, useCan } from "../auth/guards";

export type DeviceGroup = Schemas["DeviceGroupView"];
export type DeviceGroupDetail = Schemas["DeviceGroupDetail"];
export type GroupScope = Schemas["DeviceGroupScope"];
export type GroupRules = Schemas["GroupRules"];
export type GroupCondition = Schemas["GroupCondition"];
export type SaveDeviceGroup = Schemas["SaveDeviceGroup"];

export const groupsQueryOptions = queryOptions({
  queryKey: queryKeys.deviceGroups,
  queryFn: async () => unwrap(await api.GET("/api/v1/rmm/groups")).items,
});

/** One group, by short id. */
export const groupQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.deviceGroupDetails, shortId],
    queryFn: async () =>
      unwrap(await api.GET("/api/v1/rmm/groups/{id}", { params: { path: { id: shortId } } })),
  });

/** What uses a group, by id. */
export const groupUsersQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.deviceGroupUsers, id],
    queryFn: async () =>
      unwrap(await api.GET("/api/v1/rmm/groups/{id}/used-by", { params: { path: { id } } })).items,
  });

/** The groups a device is in, by its id. */
export const groupsOfDeviceQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.groupsOfDevice, id],
    queryFn: async () =>
      unwrap(await api.GET("/api/v1/rmm/devices/{id}/groups", { params: { path: { id } } })).items,
  });

/** What rules match now. */
export const groupPreviewQueryOptions = (scope: GroupScope, rules: GroupRules) =>
  queryOptions({
    queryKey: [...queryKeys.deviceGroupPreviews, scope, rules],
    queryFn: async () =>
      unwrap(await api.POST("/api/v1/rmm/groups/preview", { body: { scope, rules } })),
    placeholderData: keepPreviousData,
    retry: false,
  });

/** Whether the user may change groups of this scope. */
export function useCanManageGroups(scope?: GroupScope): boolean {
  const everywhere = useAllCompanies();
  return useCan("device_groups.manage") && (scope?.kind !== "all" || everywhere);
}

function useReload() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.deviceGroups }),
      queryClient.invalidateQueries({ queryKey: queryKeys.devicePages }),
    ]);
}

/** Creates a group, or saves the one with `id`. */
export function useSaveGroup() {
  const onSuccess = useReload();
  return useMutation({
    mutationFn: async ({
      id,
      body,
    }: {
      id?: string;
      body: SaveDeviceGroup;
    }): Promise<DeviceGroupDetail> =>
      unwrap(
        id === undefined
          ? await api.POST("/api/v1/rmm/groups", { body })
          : await api.PUT("/api/v1/rmm/groups/{id}", { params: { path: { id } }, body }),
      ),
    onSuccess,
  });
}

/** Deletes groups one after another, up to the first that is refused. */
export function useDeleteGroups() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (ids: readonly string[]) => {
      for (const id of ids) {
        const { error, response } = await api.DELETE("/api/v1/rmm/groups/{id}", {
          params: { path: { id } },
        });
        if (!response.ok) throw new ApiProblem(response.status, error);
      }
    },
    // Not the page of one that is gone: it is still being left.
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: queryKeys.deviceGroups, exact: true }),
  });
}

/** Puts devices into a static group, or takes them out. */
export function useChangeMembers() {
  const onSuccess = useReload();
  return useMutation({
    mutationFn: async ({
      group,
      devices,
      join,
    }: {
      group: string;
      devices: readonly string[];
      join: boolean;
    }) => {
      const init = { params: { path: { id: group } }, body: { device_ids: [...devices] } };
      const { error, response } = join
        ? await api.POST("/api/v1/rmm/groups/{id}/devices", init)
        : await api.POST("/api/v1/rmm/groups/{id}/devices/remove", init);
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}
