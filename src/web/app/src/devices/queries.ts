// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";

export type DeviceView = Schemas["DeviceView"];
export type DevicePage = Schemas["DevicePage"];
export type UpdateDevice = Schemas["UpdateDevice"];
export type CreateEnrollmentToken = Schemas["CreateEnrollmentToken"];
export type CreatedEnrollmentToken = Schemas["CreatedEnrollmentToken"];
export type EnrollmentTokenView = Schemas["EnrollmentTokenView"];

export type DeviceExtra = Schemas["DeviceExtra"];
export type DeviceSort = Schemas["DeviceColumn"];

export interface DeviceListParams {
  /** Only this company's devices. */
  company_id?: string;
  /** Only devices in this group. */
  group_id?: string;
  /** Words that any of the searched fields has. */
  q?: string;
  /** What else narrows the list down; see `filterParams`. */
  found_in?: Schemas["DeviceSearchField"];
  found?: string;
  in_company?: string;
  site_id?: string;
  last_user?: string;
  os?: string;
  model?: string;
  sort: DeviceSort;
  order: "asc" | "desc";
  /** Only those that meet the conditions of this view. */
  view?: string;
  /** Say more about each. */
  extras?: boolean;
  offset: number;
  limit: number;
}

/** One page of the devices the user may see. */
export const devicePageQueryOptions = (params: DeviceListParams) =>
  queryOptions({
    queryKey: [...queryKeys.devicePages, params],
    queryFn: async (): Promise<DevicePage> => {
      const { data, error, response } = await api.GET("/api/v1/rmm/devices", {
        params: { query: { ...params, q: params.q === "" ? undefined : params.q } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    placeholderData: keepPreviousData,
  });

/** One device, by short id. */
export const deviceQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.deviceDetails, shortId],
    queryFn: async (): Promise<DeviceView> => {
      const { data, error, response } = await api.GET("/api/v1/rmm/devices/{id}", {
        params: { path: { id: shortId } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** Changes a device wherever it is shown. Returns whether a list shows it. */
export function patchDevice(
  queryClient: QueryClient,
  id: string,
  change: (device: DeviceView) => DeviceView,
): boolean {
  let listed = false;
  queryClient.setQueriesData<DevicePage>({ queryKey: queryKeys.devicePages }, (page) => {
    if (page?.items.some((d) => d.id === id) !== true) return page;
    listed = true;
    return { ...page, items: page.items.map((d) => (d.id === id ? change(d) : d)) };
  });
  queryClient.setQueriesData<DeviceView>({ queryKey: queryKeys.deviceDetails }, (device) =>
    device?.id === id ? change(device) : device,
  );
  return listed;
}

/** Changes a device's friendly name or site. */
export function useUpdateDevice() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ id, body }: { id: string; body: UpdateDevice }): Promise<DeviceView> => {
      const { data, error, response } = await api.PATCH("/api/v1/rmm/devices/{id}", {
        params: { path: { id } },
        body,
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: async (device, { body }) => {
      patchDevice(queryClient, device.id, () => device);
      // Its old site has one device less, the new one more.
      if (body.site_id != null) {
        await queryClient.invalidateQueries({ queryKey: queryKeys.companySites });
      }
    },
  });
}

/** Archives a device: its agents are disconnected and refused from then on. */
export function useArchiveDevice() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.POST("/api/v1/rmm/devices/{id}/archive", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
        queryClient.invalidateQueries({ queryKey: queryKeys.companySites }),
      ]),
  });
}

/** Orders devices to remove Outpost, or takes that back. */
export function useUninstall(what: "order" | "cancel") {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (devices: string[]) => {
      const body = { device_ids: devices };
      const { data, error, response } =
        what === "order"
          ? await api.POST("/api/v1/rmm/devices/uninstall", { body })
          : await api.POST("/api/v1/rmm/devices/uninstall/cancel", { body });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
  });
}

/** The enrollment tokens the user may manage. */
export const enrollmentTokensQueryOptions = queryOptions({
  queryKey: queryKeys.enrollmentTokens,
  queryFn: async (): Promise<EnrollmentTokenView[]> => {
    const { data, error, response } = await api.GET("/api/v1/rmm/enrollment-tokens");
    if (data === undefined) throw new ApiProblem(response.status, error);
    return data;
  },
});

export async function createEnrollmentToken(
  body: CreateEnrollmentToken,
): Promise<CreatedEnrollmentToken> {
  const { data, error, response } = await api.POST("/api/v1/rmm/enrollment-tokens", { body });
  if (data === undefined) throw new ApiProblem(response.status, error);
  return data;
}

/** Revokes a token; with `ifUnused`, only if no device has used it. */
export async function revokeEnrollmentToken(id: string, ifUnused: boolean): Promise<void> {
  const { error, response } = await api.DELETE("/api/v1/rmm/enrollment-tokens/{id}", {
    params: { path: { id }, query: ifUnused ? { if_unused: true } : {} },
  });
  if (!response.ok) throw new ApiProblem(response.status, error);
}

export function useRevokeEnrollmentToken() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => revokeEnrollmentToken(id, false),
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.enrollmentTokens }),
  });
}
