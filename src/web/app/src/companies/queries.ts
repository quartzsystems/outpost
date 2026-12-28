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
/** A type or status as a company has it. */
export type Label = Schemas["LabelView"];
/** A type or status still offered, with how many companies have it. */
export type LabelSummary = Schemas["LabelSummary"];
export type LabelKind = "type" | "status";
export type Shortcut = Schemas["ShortcutView"];
export type CreateCompany = Schemas["CreateCompany"];
export type UpdateCompany = Schemas["UpdateCompany"];

export type SortKey = "name" | "type" | "status" | "favorite";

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

/** Your recents and favorites. */
export const shortcutsQueryOptions = queryOptions({
  queryKey: queryKeys.companyShortcuts,
  queryFn: async () => {
    const { data, error, response } = await api.GET("/api/v1/companies/shortcuts");
    if (data === undefined) throw new ApiProblem(response.status, error);
    return data;
  },
});

/** One company by short id, with its primary site. Opening it adds it to your recents. */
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

const labelsKey = (kind: LabelKind): readonly string[] =>
  kind === "type" ? queryKeys.companyTypes : queryKeys.companyStatuses;

/** The types or the statuses still offered, with how many companies have each. */
export const labelsQueryOptions = (kind: LabelKind) =>
  queryOptions({
    queryKey: labelsKey(kind),
    queryFn: async (): Promise<LabelSummary[]> => {
      const { data, error, response } =
        kind === "type"
          ? await api.GET("/api/v1/company-types")
          : await api.GET("/api/v1/company-statuses");
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

export const typesQueryOptions = labelsQueryOptions("type");
export const statusesQueryOptions = labelsQueryOptions("status");

/** After a change: every company list, page and shortcut. */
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

export function useSetFavorite() {
  const refresh = useRefresh();
  const queryClient = useQueryClient();
  return useMutation({
    // Show the star at once; the lists catch up when they reload.
    onMutate: ({ id, favorite }: { id: string; favorite: boolean }) => {
      queryClient.setQueriesData<Schemas["CompanyPage"]>(
        { queryKey: queryKeys.companyPages },
        (page) =>
          page === undefined
            ? page
            : { ...page, items: page.items.map((o) => (o.id === id ? { ...o, favorite } : o)) },
      );
    },
    mutationFn: async ({ id, favorite }: { id: string; favorite: boolean }) => {
      const params = { params: { path: { id } } };
      const { error, response } = favorite
        ? await api.PUT("/api/v1/companies/{id}/favorite", params)
        : await api.DELETE("/api/v1/companies/{id}/favorite", params);
      if (!response.ok) throw new ApiProblem(response.status, error);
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

/** Adds a type or status; returns it. */
export function useCreateLabel(kind: LabelKind) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (name: string): Promise<LabelSummary> => {
      const { data, error, response } =
        kind === "type"
          ? await api.POST("/api/v1/company-types", { body: { name } })
          : await api.POST("/api/v1/company-statuses", { body: { name } });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: (label) => {
      queryClient.setQueryData<LabelSummary[]>(labelsKey(kind), (old) =>
        [...(old ?? []), label].sort((a, b) => a.name.localeCompare(b.name)),
      );
    },
  });
}

/** After renaming or archiving one: the list, and every company that shows it. */
function useRefreshLabels(kind: LabelKind) {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: labelsKey(kind) }),
      queryClient.invalidateQueries({ queryKey: queryKeys.companies }),
    ]);
}

export function useRenameLabel(kind: LabelKind) {
  const refresh = useRefreshLabels(kind);
  return useMutation({
    mutationFn: async ({ id, name }: { id: string; name: string }) => {
      const params = { params: { path: { id } }, body: { name } };
      const { data, error, response } =
        kind === "type"
          ? await api.PATCH("/api/v1/company-types/{id}", params)
          : await api.PATCH("/api/v1/company-statuses/{id}", params);
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSuccess: refresh,
  });
}

export function useArchiveLabel(kind: LabelKind) {
  const refresh = useRefreshLabels(kind);
  return useMutation({
    mutationFn: async (id: string) => {
      const params = { params: { path: { id } } };
      const { error, response } =
        kind === "type"
          ? await api.POST("/api/v1/company-types/{id}/archive", params)
          : await api.POST("/api/v1/company-statuses/{id}/archive", params);
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: refresh,
  });
}
