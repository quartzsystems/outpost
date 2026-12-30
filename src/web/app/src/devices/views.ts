// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The views of the tables of devices: the two that everybody has, and those
// people make for themselves.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type DeviceTable = Schemas["DeviceTable"];
export type OwnView = Schemas["DeviceTableView"];
export type ViewCondition = Schemas["ViewCondition"];
export type ViewOperator = Schemas["ViewOperator"];

/** What `?view=` names: one of these two, or a view of one's own by its id. */
export type BuiltIn = "general" | "patching";

const table = (name: string, columns: DeviceTable["columns"]): DeviceTable => ({
  name,
  description: "",
  opens_first: false,
  density: "normal",
  rows_per_page: 50,
  sort: "name",
  descending: false,
  refresh_seconds: 0,
  columns,
  conditions: [],
});

export const BUILT_IN: Record<BuiltIn, DeviceTable> = {
  general: table("General", [
    "friendly_name",
    "remote",
    "device_type",
    "company",
    "site",
    "last_user",
    "last_restart",
    "os",
    "alerts",
  ]),
  patching: table("Patching", [
    "friendly_name",
    "company",
    "site",
    "os",
    "compliance",
    "pending",
    "missing",
    "restart_pending",
    "last_assessed",
    "update_policy",
  ]),
};

export const isBuiltIn = (view: string): view is BuiltIn => view in BUILT_IN;

/** A view without what makes it somebody's. */
export function tableOf(v: OwnView): DeviceTable {
  return {
    name: v.name,
    description: v.description,
    opens_first: v.opens_first,
    density: v.density,
    rows_per_page: v.rows_per_page,
    sort: v.sort,
    descending: v.descending,
    refresh_seconds: v.refresh_seconds,
    columns: v.columns,
    conditions: v.conditions,
  };
}

/** One's own views: the starred ones as they were starred, then by name. */
export const viewsQueryOptions = queryOptions({
  queryKey: queryKeys.deviceViews,
  queryFn: async (): Promise<OwnView[]> => unwrap(await api.GET("/api/v1/rmm/device-views")).items,
});

function useChange<T, R>(mutationFn: (input: T) => Promise<R>) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.deviceViews }),
        // Its conditions may let others through now.
        queryClient.invalidateQueries({ queryKey: queryKeys.devicePages }),
      ]),
  });
}

/** Adds a view, or changes the one with this id. */
export const useSaveView = () =>
  useChange(async ({ id, body }: { id: string | null; body: DeviceTable }): Promise<OwnView> =>
    unwrap(
      id === null
        ? await api.POST("/api/v1/rmm/device-views", { body })
        : await api.PUT("/api/v1/rmm/device-views/{id}", { params: { path: { id } }, body }),
    ),
  );

export const useStarView = () =>
  useChange(async ({ id, starred }: { id: string; starred: boolean }): Promise<OwnView> =>
    unwrap(
      await api.PUT("/api/v1/rmm/device-views/{id}/star", {
        params: { path: { id } },
        body: { starred },
      }),
    ),
  );

export const useDeleteView = () =>
  useChange(async (id: string): Promise<void> => {
    const { error, response } = await api.DELETE("/api/v1/rmm/device-views/{id}", {
      params: { path: { id } },
    });
    if (!response.ok) throw new ApiProblem(response.status, error);
  });
