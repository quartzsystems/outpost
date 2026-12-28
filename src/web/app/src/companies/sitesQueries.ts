// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";

export type SiteView = Schemas["SiteView"];
export type SiteBody = Schemas["SiteBody"];

/** A company's sites, by company id. */
export const sitesQueryOptions = (company: string) =>
  queryOptions({
    queryKey: [...queryKeys.companySites, company],
    queryFn: async (): Promise<SiteView[]> => {
      const { data, error, response } = await api.GET("/api/v1/companies/{id}/sites", {
        params: { path: { id: company } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** After a change: the company's sites, home and activity, the devices that name one, and their packages. */
function useRefresh() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.companies }),
      queryClient.invalidateQueries({ queryKey: queryKeys.devices }),
      queryClient.invalidateQueries({ queryKey: queryKeys.packages }),
    ]);
}

/** Adds a site to a company, or changes one (`id`). */
export function useSaveSite(company: string) {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async ({ id, body }: { id: string | null; body: SiteBody }) => {
      const { error, response } =
        id === null
          ? await api.POST("/api/v1/companies/{id}/sites", {
              params: { path: { id: company } },
              body,
            })
          : await api.PUT("/api/v1/companies/{id}/sites/{site_id}", {
              params: { path: { id: company, site_id: id } },
              body,
            });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess: refresh,
  });
}

export function useDeleteSite(company: string) {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.DELETE("/api/v1/companies/{id}/sites/{site_id}", {
        params: { path: { id: company, site_id: id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: refresh,
  });
}
