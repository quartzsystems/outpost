// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { keepPreviousData, queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";

export type CompanyView = Schemas["CompanyView"];
export type CompanyDetail = Schemas["CompanyDetail"];
export type Site = Schemas["SiteBody"];
export type CreateCompany = Schemas["CreateCompany"];
export type UpdateCompany = Schemas["UpdateCompany"];

export type SortKey = "name" | "sites" | "devices" | "created_at" | "updated_at";

export interface ListParams {
  q: string;
  sort: SortKey;
  order: "asc" | "desc";
  offset: number;
  limit: number;
}

/** One page of the companies list. */
export const companyPageQueryOptions = (params: ListParams) =>
  queryOptions({
    queryKey: [...queryKeys.companyPages, params],
    queryFn: async () => {
      const { data, error, response } = await api.GET("/api/v1/companies", {
        params: { query: { ...params, q: params.q === "" ? undefined : params.q } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    placeholderData: keepPreviousData,
  });

/** One company by short id, with its primary site. */
export const companyQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.companyDetails, shortId],
    queryFn: async (): Promise<CompanyDetail> => {
      const { data, error, response } = await api.GET("/api/v1/companies/{id}", {
        params: { path: { id: shortId } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** After a change: every company list and page. */
function useRefresh() {
  const queryClient = useQueryClient();
  return () => queryClient.invalidateQueries({ queryKey: queryKeys.companies });
}

export function useCreateCompany() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (body: CreateCompany): Promise<CompanyDetail> => {
      const { data, error, response } = await api.POST("/api/v1/companies", { body });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: refresh,
  });
}

export function useUpdateCompany() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async ({ id, body }: { id: string; body: UpdateCompany }) => {
      const { data, error, response } = await api.PATCH("/api/v1/companies/{id}", {
        params: { path: { id } },
        body,
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: refresh,
  });
}

/** Archives each company; stops at the first that fails. */
export function useArchiveCompanies() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (ids: readonly string[]) => {
      for (const id of ids) {
        const { error, response } = await api.POST("/api/v1/companies/{id}/archive", {
          params: { path: { id } },
        });
        if (!response.ok) throw new ApiProblem(response.status, error);
      }
    },
    onSettled: refresh,
  });
}

/** Sets the logo to an image already made small (see `prepareLogo`), or removes it with `null`. */
export async function saveLogo(id: string, logo: Blob | null): Promise<void> {
  const params = { params: { path: { id } } };
  if (logo === null) {
    const { error, response } = await api.DELETE("/api/v1/companies/{id}/logo", params);
    if (!response.ok) throw new ApiProblem(response.status, error);
    return;
  }
  const { error, response } = await api.PUT("/api/v1/companies/{id}/logo", {
    ...params,
    // The image goes as it is, not as JSON.
    body: logo as unknown as number[],
    bodySerializer: (body: unknown) => body as Blob,
    headers: { "Content-Type": logo.type },
  });
  if (!response.ok) throw new ApiProblem(response.status, error);
}
