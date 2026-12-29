// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { keepPreviousData, queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";
import type { paths } from "../api/schema";

/** An update on a device. */
export type DeviceUpdate = Schemas["DeviceUpdateView"];
/** An update, with on how many devices it stands how. */
export type GroupedUpdate = Schemas["UpdateView"];
export type UpdateStatus = Schemas["UpdateStatus"];
export type UpdateInstall = Schemas["UpdateInstallView"];
export type UpdateSummary = Schemas["DeviceUpdateSummary"];
export type PatchOrder = Schemas["PatchOrderView"];
export type PatchAction = Schemas["PatchAction"];
export type PatchJobSummary = Schemas["PatchJobSummary"];

type Query<P extends "/api/v1/rmm/updates" | "/api/v1/rmm/update-history"> = NonNullable<
  paths[P]["get"]["parameters"]["query"]
>;
export type UpdateFilter = Query<"/api/v1/rmm/updates">;
export type UpdateSort = NonNullable<UpdateFilter["sort"]>;
/** `last`: in seconds, counted back when it is asked for. */
export type UpdateHistoryFilter = Query<"/api/v1/rmm/update-history"> & { last?: number };

/** A page of updates, one row for each device that needs or has one. */
export const updatePageQueryOptions = (filter: UpdateFilter) =>
  queryOptions({
    queryKey: [...queryKeys.updates, "page", filter],
    queryFn: async () =>
      unwrap(await api.GET("/api/v1/rmm/updates", { params: { query: filter } })),
    placeholderData: keepPreviousData,
  });

/** A page of updates, one row for each. */
export const groupedUpdatesQueryOptions = (filter: UpdateFilter) =>
  queryOptions({
    queryKey: [...queryKeys.updates, "grouped", filter],
    queryFn: async () =>
      unwrap(await api.GET("/api/v1/rmm/updates/grouped", { params: { query: filter } })),
    placeholderData: keepPreviousData,
  });

/** What was installed, the newest first. */
export const updateHistoryQueryOptions = ({ last, ...filter }: UpdateHistoryFilter) =>
  queryOptions({
    queryKey: [...queryKeys.updates, "history", { ...filter, last }],
    queryFn: async () => {
      const from =
        last === undefined ? filter.from : new Date(Date.now() - last * 1000).toISOString();
      return unwrap(
        await api.GET("/api/v1/rmm/update-history", { params: { query: { ...filter, from } } }),
      );
    },
    placeholderData: keepPreviousData,
  });

/** How one device stands, by its id. */
export const deviceUpdatesQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.deviceUpdates, device],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/updates", { params: { path: { id: device } } }),
      ),
  });

/** On how many devices something would be done, and which would be skipped. */
export const patchPreviewQueryOptions = (action: PatchAction, devices: readonly string[]) =>
  queryOptions({
    queryKey: [...queryKeys.updates, "preview", action, devices],
    queryFn: async () =>
      unwrap(
        await api.POST("/api/v1/rmm/patching/jobs/preview", {
          body: { action, device_ids: [...devices] },
        }),
      ),
    // Who is online changes all the time.
    gcTime: 0,
  });

function useReloadUpdates() {
  const queryClient = useQueryClient();
  return () => queryClient.invalidateQueries({ queryKey: queryKeys.updates });
}

/** Has devices assess, install what they are to have, or restart. */
export function usePatchJob() {
  const onSuccess = useReloadUpdates();
  return useMutation({
    mutationFn: async (body: Schemas["NewPatchJob"]) =>
      unwrap(await api.POST("/api/v1/rmm/patching/jobs", { body })),
    onSuccess,
  });
}

/** Has chosen updates installed. */
export function useInstallUpdates() {
  const onSuccess = useReloadUpdates();
  return useMutation({
    mutationFn: async (body: Schemas["InstallUpdates"]) =>
      unwrap(await api.POST("/api/v1/rmm/updates/install", { body })),
    onSuccess,
  });
}

/** Calls off what a device was to do. */
export function useCancelOrder() {
  const onSettled = useReloadUpdates();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.POST("/api/v1/rmm/patching/runs/{id}/cancel", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled,
  });
}
