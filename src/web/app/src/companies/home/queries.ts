// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../../api/client";
import { ApiProblem } from "../../api/problem";
import { queryKeys } from "../../api/queryKeys";

export type CompanyHome = Schemas["CompanyHome"];
export type ActivityEntry = Schemas["ActivityEntry"];

/** A company's Quick Notes and sites, by short id. */
export const homeQueryOptions = (company: string) =>
  queryOptions({
    queryKey: [...queryKeys.companyHome, company],
    queryFn: async (): Promise<CompanyHome> => {
      const { data, error, response } = await api.GET("/api/v1/companies/{id}/home", {
        params: { path: { id: company } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** A company's latest `limit` changes, newest first. */
export const activityQueryOptions = (company: string, limit: number) =>
  queryOptions({
    queryKey: [...queryKeys.companyActivity, company, limit],
    queryFn: async (): Promise<ActivityEntry[]> => {
      const { data, error, response } = await api.GET("/api/v1/companies/{id}/activity", {
        params: { path: { id: company }, query: { limit } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** Replaces a company's Quick Notes (by its id). */
export function useSetQuickNotes(id: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (quickNotes: string) => {
      const { error, response } = await api.PUT("/api/v1/companies/{id}/quick-notes", {
        params: { path: { id } },
        body: { quick_notes: quickNotes },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.companyHome }),
        queryClient.invalidateQueries({ queryKey: queryKeys.companyActivity }),
      ]),
  });
}
