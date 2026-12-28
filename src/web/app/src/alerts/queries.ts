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
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type AlertView = Schemas["AlertView"];
export type AlertPage = Schemas["AlertPage"];
export type Severity = Schemas["SeverityView"];
export type AlertStatus = "open" | "closed";

export type AlertSort =
  | "severity"
  | "check"
  | "message"
  | "device"
  | "company"
  | "site"
  | "opened"
  | "acknowledged_by"
  | "closed";

export interface AlertListParams {
  status: AlertStatus;
  company_id?: string;
  device_id?: string;
  q: string;
  sort: AlertSort;
  order: "asc" | "desc";
  offset: number;
  limit: number;
}

/** One page of the alerts the user may see. */
export const alertPageQueryOptions = (params: AlertListParams) =>
  queryOptions({
    queryKey: [...queryKeys.alerts, params],
    queryFn: async (): Promise<AlertPage> =>
      unwrap(
        await api.GET("/api/v1/rmm/alerts", {
          params: {
            query: { ...params, q: params.q === "" ? undefined : params.q },
          },
        }),
      ),
    placeholderData: keepPreviousData,
  });

/** Shows an alert as it is now in the lists that hold it. */
export function patchAlert(queryClient: QueryClient, alert: AlertView): void {
  queryClient.setQueriesData<AlertPage>({ queryKey: queryKeys.alerts }, (page) =>
    page?.items.some((a) => a.id === alert.id) === true
      ? {
          ...page,
          items: page.items.map((a) => (a.id === alert.id ? alert : a)),
        }
      : page,
  );
}

export type AlertDeed = "acknowledge" | "close";

/** Acknowledges or closes alerts. */
export function useAlertDeed() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ deed, ids }: { deed: AlertDeed; ids: string[] }): Promise<AlertView[]> =>
      unwrap(await api.POST(`/api/v1/rmm/alerts/${deed}`, { body: { ids } })),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.alerts }),
        queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
      ]),
  });
}

export type AlertSettings = Schemas["AlertSettingsView"];

export const alertSettingsQueryOptions = queryOptions({
  queryKey: queryKeys.alertSettings,
  queryFn: async (): Promise<AlertSettings> => unwrap(await api.GET("/api/v1/rmm/alert-settings")),
});

export function useUpdateAlertSettings() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (body: AlertSettings): Promise<AlertSettings> =>
      unwrap(await api.PUT("/api/v1/rmm/alert-settings", { body })),
    onSuccess: (saved) => {
      queryClient.setQueryData(queryKeys.alertSettings, saved);
    },
  });
}
