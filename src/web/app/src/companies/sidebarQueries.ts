// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The sidebar inside a company: the default layout, and a
// company's own in its place.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { SIDEBAR_PAGE_ORDER } from "./sections";

export type SidebarLayout = Schemas["SidebarLayoutView"];
export type SidebarHeader = Schemas["SidebarHeader"];
export type CompanySidebar = Schemas["CompanySidebar"];

/** The server's built-in default: every page under Manage. */
export const BUILT_IN_SIDEBAR: SidebarLayout = {
  groups: [{ title: "Manage", items: [...SIDEBAR_PAGE_ORDER] }],
};

export const companySidebarQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.companySidebars, shortId],
    queryFn: async (): Promise<CompanySidebar> => {
      const { data, error, response } = await api.GET("/api/v1/companies/{id}/sidebar", {
        params: { path: { id: shortId } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

export const defaultSidebarQueryOptions = queryOptions({
  queryKey: queryKeys.defaultSidebar,
  queryFn: async (): Promise<SidebarLayout> => {
    const { data, error, response } = await api.GET("/api/v1/settings/company-sidebar");
    if (data === undefined) throw new ApiProblem(response.status, error);
    return data;
  },
});

/** Every company's sidebar may change with the default. */
function useRefresh() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.defaultSidebar }),
      queryClient.invalidateQueries({ queryKey: queryKeys.companySidebars }),
    ]);
}

export function useSaveDefaultSidebar() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (body: SidebarLayout): Promise<SidebarLayout> => {
      const { data, error, response } = await api.PUT("/api/v1/settings/company-sidebar", {
        body,
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: refresh,
  });
}

export function useSaveCompanySidebar(shortId: string) {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (body: SidebarLayout): Promise<CompanySidebar> => {
      const { data, error, response } = await api.PUT("/api/v1/companies/{id}/sidebar", {
        params: { path: { id: shortId } },
        body,
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: refresh,
  });
}

export function useResetCompanySidebar(shortId: string) {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async () => {
      const { error, response } = await api.DELETE("/api/v1/companies/{id}/sidebar", {
        params: { path: { id: shortId } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess: refresh,
  });
}
