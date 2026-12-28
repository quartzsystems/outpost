// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";
import { useReloadPolicies } from "../policies/queries";

export type PackageView = Schemas["PackageView"];
export type SavePackage = Schemas["SavePackage"];
export type SitePackage = Schemas["SitePackageView"];

export const packagesQueryOptions = queryOptions({
  queryKey: queryKeys.packages,
  queryFn: async () => unwrap(await api.GET("/api/v1/rmm/packages")).items,
});

/** One package, by short id. */
export const packageQueryOptions = (shortId: string) =>
  queryOptions({
    queryKey: [...queryKeys.packageDetails, shortId],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/packages/{id}", { params: { path: { id: shortId } } }),
      ),
  });

/** The package of each of a company's sites, or of every site. */
export const sitePackagesQueryOptions = (company?: string) =>
  queryOptions({
    queryKey: [...queryKeys.sitePackages, company ?? "all"],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/site-packages", {
          params: { query: company === undefined ? {} : { company_id: company } },
        }),
      ).items,
  });

/** Creates a package, or saves the one with `id`. */
export function useSavePackage() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: async ({ id, body }: { id?: string; body: SavePackage }): Promise<PackageView> =>
      unwrap(
        id === undefined
          ? await api.POST("/api/v1/rmm/packages", { body })
          : await api.PUT("/api/v1/rmm/packages/{id}", { params: { path: { id } }, body }),
      ),
    onSuccess,
  });
}

export function useDeletePackage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.DELETE("/api/v1/rmm/packages/{id}", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    // Not the page of the one that is gone: it is still being left.
    onSuccess: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.packages, exact: true }),
        queryClient.invalidateQueries({ queryKey: queryKeys.policies }),
      ]),
  });
}

export function useSetDefaultPackage() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.POST("/api/v1/rmm/packages/{id}/default", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}

/** Gives sites a package of their own, or with null the default. */
export function useAssignPackage() {
  const onSuccess = useReloadPolicies();
  return useMutation({
    mutationFn: async ({ sites, package: id }: { sites: string[]; package: string | null }) => {
      const { error, response } = await api.PUT("/api/v1/rmm/site-packages", {
        body: { site_ids: sites, package_id: id },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSuccess,
  });
}
