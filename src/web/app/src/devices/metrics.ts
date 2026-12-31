// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What a device measures: samples as they come, and the history the server
// keeps.

import { queryOptions, useQuery, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { api, type Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type Sample = Schemas["SampleView"];
export type MetricHistory = Schemas["MetricHistory"];
export type MetricGroup = "cpu" | "memory" | "network" | "disk";
export type HistoryRange = "1h" | "24h" | "7d" | "30d";
export type Range = "live" | HistoryRange;

/** How much of the live samples is kept, and shown. */
export const LIVE_MS = 5 * 60_000;
/** The server lets go of a device after 30 seconds without this. */
const RENEW_EVERY = 20_000;

const samplesKey = (device: string) => [...queryKeys.samples, device];

/** Adds samples to those of a device; some may come twice, or out of order. */
export function addSamples(queryClient: QueryClient, device: string, samples: Sample[]): void {
  queryClient.setQueryData<Sample[]>(samplesKey(device), (known = []) => {
    const all = new Map(known.map((s) => [s.at, s]));
    for (const s of samples) all.set(s.at, s);
    const sorted = [...all.values()].sort((a, b) => a.at - b.at);
    const from = (sorted.at(-1)?.at ?? 0) - LIVE_MS;
    return sorted.filter((s) => s.at >= from);
  });
}

/** A device's samples of the last minutes, oldest first. */
export function useSamples(device: string): Sample[] {
  // Only the event stream writes them.
  const { data } = useQuery<Sample[]>({
    queryKey: samplesKey(device),
    queryFn: () => [],
    enabled: false,
  });
  return data ?? [];
}

/**
 * Has the server send a device's samples over the event stream while the page
 * is open and in view. `started` is what `useDeviceEvents` returns.
 */
export function useWatch(device: string, started: number, on: boolean, fast: boolean): void {
  useEffect(() => {
    if (started === 0 || !on) return;
    const watch = (replay: boolean) => {
      if (document.hidden) return;
      // One that fails is made up for by the next.
      api
        .POST("/api/v1/rmm/devices/{id}/watch", {
          params: { path: { id: device } },
          body: { fast, replay },
        })
        .catch(() => undefined);
    };
    watch(true);
    const timer = window.setInterval(() => {
      watch(false);
    }, RENEW_EVERY);
    return () => {
      window.clearInterval(timer);
    };
  }, [device, started, on, fast]);
}

/** What the server kept of a metric. */
export const historyQueryOptions = (device: string, metric: MetricGroup, range: HistoryRange) =>
  queryOptions({
    queryKey: [...queryKeys.metrics, device, metric, range],
    queryFn: async (): Promise<MetricHistory> =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/metrics", {
          params: { path: { id: device }, query: { metric, range } },
        }),
      ),
    // A new point every minute; the longer ranges have one an hour.
    refetchInterval: range === "1h" || range === "24h" ? 60_000 : 10 * 60_000,
  });

/** One moment of a chart; a series without a value then is null. */
export type ChartRow = { at: number } & Record<string, number | null>;

/** Rows by time, with an empty one wherever `step` (ms) was missed, so that no
 * line is drawn across a gap. */
export function withGaps(rows: ChartRow[], step: number): ChartRow[] {
  const out: ChartRow[] = [];
  for (const row of rows) {
    const last = out.at(-1);
    if (last !== undefined && row.at - last.at > step * 2.5) {
      const empty: ChartRow = { at: last.at + step };
      for (const key of Object.keys(row)) if (key !== "at") empty[key] = null;
      out.push(empty);
    }
    out.push(row);
  }
  return out;
}

/** A history's series as rows; `names` says what each kind is called. */
export function historyRows(
  history: MetricHistory,
  names: Partial<Record<MetricHistory["series"][number]["kind"], string>>,
): ChartRow[] {
  const rows = new Map<number, ChartRow>();
  for (const series of history.series) {
    const name = names[series.kind];
    if (name === undefined) continue;
    for (const p of series.points) {
      const at = p.at * 1000;
      const row = rows.get(at) ?? { at };
      row[name] = p.value;
      rows.set(at, row);
    }
  }
  return withGaps(
    [...rows.values()].sort((a, b) => a.at - b.at),
    history.step * 1000,
  );
}

export type Hardware = Schemas["HardwareView"];
export type Software = Schemas["SoftwareView"];

export const hardwareQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.hardware, device],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/hardware", {
          params: { path: { id: device } },
        }),
      ),
  });

export const softwareQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.software, device],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/software", {
          params: { path: { id: device } },
        }),
      ),
  });

/** What runs on a hypervisor. */
export const guestsQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.guests, device],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/guests", {
          params: { path: { id: device } },
        }),
      ),
  });

/** The hypervisor that a device is a virtual machine on. */
export const hypervisorQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.hypervisor, device],
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/hypervisor", {
          params: { path: { id: device } },
        }),
      ),
  });

/** Changes a device wherever it is shown as a virtual machine. */
export function patchGuest(
  queryClient: QueryClient,
  id: string,
  change: (device: Schemas["GuestDevice"]) => Schemas["GuestDevice"],
): void {
  queryClient.setQueriesData<Schemas["DeviceGuests"]>({ queryKey: queryKeys.guests }, (list) =>
    list?.items.some((g) => g.device?.id === id) === true
      ? {
          ...list,
          items: list.items.map((g) =>
            g.device?.id === id ? { ...g, device: change(g.device) } : g,
          ),
        }
      : list,
  );
}
