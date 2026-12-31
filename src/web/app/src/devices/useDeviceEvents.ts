// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import type { Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { patchAlert } from "../alerts/queries";
import { addOutput } from "../jobs/output";
import { patchCounts, patchRuns } from "../jobs/queries";
import { addSamples, patchGuest } from "./metrics";
import { patchDevice } from "./queries";

type DeviceStreamEvent = Schemas["DeviceStreamEvent"];

const STREAM = "/api/v1/rmm/events";
/** At most one reload of the lists in this time, however many devices change. */
const RELOAD_EVERY = 2000;
/** How long to wait before connecting again once the browser has given up. */
const RECONNECT_AFTER = 5000;

/**
 * Keeps the devices, alerts, jobs and runs shown up to date from the server's event stream
 * while the calling page is open and in view. Returns how often the stream has
 * started, 0 while it has not: what is asked for live comes only over it.
 */
export function useDeviceEvents(): number {
  const queryClient = useQueryClient();
  const [started, setStarted] = useState(0);
  useEffect(
    () =>
      follow(queryClient, () => {
        setStarted((n) => n + 1);
      }),
    [queryClient],
  );
  return started;
}

/** Follows the stream until the returned function is called. */
function follow(queryClient: QueryClient, onStart: () => void): () => void {
  let source: EventSource | null = null;
  let reconnect: number | undefined;
  let reload: number | undefined;

  const reloadLists = () => {
    void queryClient.invalidateQueries({ queryKey: queryKeys.devices });
    void queryClient.invalidateQueries({ queryKey: queryKeys.alerts });
  };
  let reloadJobs: number | undefined;
  /** Jobs and runs change often, and mostly say how in the event itself. */
  const reloadJobsSoon = () => {
    reloadJobs ??= window.setTimeout(() => {
      reloadJobs = undefined;
      void queryClient.invalidateQueries({ queryKey: queryKeys.jobs });
      void queryClient.invalidateQueries({ queryKey: queryKeys.runs });
    }, RELOAD_EVERY);
  };
  const reloadSoon = () => {
    reload ??= window.setTimeout(() => {
      reload = undefined;
      reloadLists();
    }, RELOAD_EVERY);
  };

  let reloadGroups: number | undefined;
  const reloadGroupsSoon = () => {
    reloadGroups ??= window.setTimeout(() => {
      reloadGroups = undefined;
      void queryClient.invalidateQueries({ queryKey: queryKeys.deviceGroups });
      void queryClient.invalidateQueries({ queryKey: queryKeys.devicePages });
    }, RELOAD_EVERY);
  };

  let reloadUpdates: number | undefined;
  const reloadUpdatesSoon = () => {
    reloadUpdates ??= window.setTimeout(() => {
      reloadUpdates = undefined;
      void queryClient.invalidateQueries({ queryKey: queryKeys.updates });
    }, RELOAD_EVERY);
  };

  const apply = (event: DeviceStreamEvent) => {
    if (event.type === "samples") {
      addSamples(queryClient, event.device_id, event.samples);
      return;
    }
    if (event.type === "run_output") {
      addOutput(queryClient, event.run_id, event.pieces);
      return;
    }
    if (event.type === "runs") {
      if (patchRuns(queryClient, event.runs)) reloadJobsSoon();
      // One may be what a person asked of a device whose updates are shown.
      const shown = (id: string) =>
        queryClient.getQueryData([...queryKeys.deviceUpdates, id]) !== undefined;
      if (event.runs.some((r) => shown(r.device_id))) reloadUpdatesSoon();
      return;
    }
    if (event.type === "job_counts") {
      if (patchCounts(queryClient, event.job_id, event.counts)) reloadJobsSoon();
      return;
    }
    if (event.type === "group_members") {
      reloadGroupsSoon();
      return;
    }
    if (event.type === "guests") {
      for (const id of event.device_ids) {
        void queryClient.invalidateQueries({ queryKey: [...queryKeys.guests, id] });
        void queryClient.invalidateQueries({ queryKey: [...queryKeys.hypervisor, id] });
      }
      return;
    }
    if (event.type === "update_progress") {
      queryClient.setQueryData<Schemas["DeviceUpdateSummary"]>(
        [...queryKeys.deviceUpdates, event.device_id],
        (summary) => summary && { ...summary, progress: event.progress },
      );
      return;
    }
    // An answer already on its way may be from before this event.
    if (event.type !== "reset" && queryClient.isFetching({ queryKey: queryKeys.devices }) > 0) {
      reloadSoon();
    }
    switch (event.type) {
      case "reset":
        // The stream has just started, or missed something.
        reloadLists();
        void queryClient.invalidateQueries({ queryKey: queryKeys.deviceGroups });
        void queryClient.invalidateQueries({ queryKey: queryKeys.guests });
        void queryClient.invalidateQueries({ queryKey: queryKeys.hypervisor });
        void queryClient.invalidateQueries({ queryKey: queryKeys.jobs });
        void queryClient.invalidateQueries({ queryKey: queryKeys.runs });
        void queryClient.invalidateQueries({ queryKey: queryKeys.updates });
        void queryClient.invalidateQueries({ queryKey: queryKeys.remoteSessions });
        onStart();
        break;
      case "alert":
        // Which list it is in, and where, the server knows.
        patchAlert(queryClient, event.alert);
        reloadSoon();
        break;
      case "status":
        patchDevice(queryClient, event.device_id, (d) => ({
          ...d,
          agents: {
            ...d.agents,
            [event.agent]: {
              ...d.agents[event.agent],
              online: event.online,
              last_seen_at: event.last_seen_at,
            },
          },
        }));
        if (event.agent === "rmm") {
          patchGuest(queryClient, event.device_id, (d) => ({
            ...d,
            agent: { ...d.agent, online: event.online, last_seen_at: event.last_seen_at },
          }));
        }
        break;
      case "updated":
        // One no list shows may be new.
        if (!patchDevice(queryClient, event.device.id, () => event.device)) reloadSoon();
        patchGuest(queryClient, event.device.id, (d) => ({
          ...d,
          agent: event.device.agents.rmm,
          open_alerts: event.device.alerts.open,
        }));
        break;
      case "patching":
        for (const { device_id, patching } of event.devices) {
          patchDevice(queryClient, device_id, (d) => ({ ...d, patching }));
        }
        reloadUpdatesSoon();
        break;
      case "remote_session":
        patchDevice(queryClient, event.device_id, (d) => ({
          ...d,
          remote_user: event.remote_user,
        }));
        void queryClient.invalidateQueries({ queryKey: queryKeys.remoteSessions });
        break;
      case "removed":
        reloadSoon();
        break;
    }
  };

  const open = () => {
    window.clearTimeout(reconnect);
    source = new EventSource(STREAM);
    source.onmessage = (message: MessageEvent<string>) => {
      apply(JSON.parse(message.data) as DeviceStreamEvent);
    };
    source.onerror = () => {
      // The browser reconnects by itself unless the server refused.
      if (source?.readyState !== EventSource.CLOSED) return;
      window.clearTimeout(reconnect);
      reconnect = window.setTimeout(open, RECONNECT_AFTER);
    };
  };
  const close = () => {
    window.clearTimeout(reconnect);
    source?.close();
    source = null;
  };

  // A tab in the background holds no connection: over HTTP/1.1 a browser
  // allows only six per server, for all its tabs. Coming back starts with a
  // reset, which reloads.
  const onVisibility = () => {
    if (document.hidden) close();
    else if (source === null) open();
  };
  document.addEventListener("visibilitychange", onVisibility);
  onVisibility();
  return () => {
    document.removeEventListener("visibilitychange", onVisibility);
    window.clearTimeout(reload);
    window.clearTimeout(reloadJobs);
    window.clearTimeout(reloadGroups);
    window.clearTimeout(reloadUpdates);
    close();
  };
}
