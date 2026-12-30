// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Searching devices by anything: what a text could mean, and the filters that
// come of it.

import { keepPreviousData, queryOptions } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";
import type { DeviceSearch } from "./deviceSearch";

export type DeviceSearchField = Schemas["DeviceSearchField"];
export type DeviceSuggestion = Schemas["DeviceSuggestion"];
export type DeviceSuggestions = Schemas["DeviceSuggestions"];

/** Shorter texts suggest nothing. */
export const SHORTEST = 2;

export const FIELD_LABEL: Record<DeviceSearchField, string> = {
  company: "Company",
  site: "Site",
  last_user: "Last User",
  device: "Device",
  serial_number: "Serial Number",
  address: "IP or MAC Address",
  os: "Operating System",
  model: "Model",
};

/** Among which devices is searched. */
export interface SearchScope {
  company_id?: string;
  group_id?: string;
  /** A view with conditions. */
  view?: string;
}

/** What a text could mean. */
export const suggestionsQueryOptions = (q: string, scope: SearchScope) =>
  queryOptions({
    queryKey: [...queryKeys.deviceSuggestions, q, scope],
    queryFn: async ({ signal }): Promise<DeviceSuggestions[]> =>
      unwrap(
        await api.GET("/api/v1/rmm/device-search", { params: { query: { q, ...scope } }, signal }),
      ).groups,
    enabled: q.length >= SHORTEST,
    placeholderData: keepPreviousData,
    staleTime: 10_000,
  });

/** The filter that choosing a suggestion sets, or null when it opens a device. */
export function filterOf(field: DeviceSearchField, s: DeviceSuggestion): DeviceSearch | null {
  switch (field) {
    case "company":
      return { company: s.id ?? undefined };
    case "site":
      return { site: s.id ?? undefined };
    case "last_user":
      return { user: s.text };
    case "os":
      return { os: s.text };
    case "model":
      return { model: s.text };
    default:
      return null;
  }
}

/** The parts of the address that are filters, as the server takes them. */
export function filterParams(s: DeviceSearch) {
  return {
    ...(s.q === undefined ? {} : { q: s.q }),
    ...(s.in === undefined ? {} : { found_in: s.in, found: s.found }),
    ...(s.company === undefined ? {} : { in_company: s.company }),
    ...(s.site === undefined ? {} : { site_id: s.site }),
    ...(s.user === undefined ? {} : { last_user: s.user }),
    ...(s.os === undefined ? {} : { os: s.os }),
    ...(s.model === undefined ? {} : { model: s.model }),
  };
}
