// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import type { Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { patchDevice } from "./queries";

type DeviceStreamEvent = Schemas["DeviceStreamEvent"];

const STREAM = "/api/v1/rmm/events";
/** At most one reload of the lists in this time, however many devices change. */
const RELOAD_EVERY = 2000;
/** How long to wait before connecting again once the browser has given up. */
const RECONNECT_AFTER = 5000;

/**
 * Keeps the devices shown up to date from the server's event stream while the
 * calling page is open and in view.
 */
export function useDeviceEvents(): void {
  const queryClient = useQueryClient();
  useEffect(() => follow(queryClient), [queryClient]);
}

/** Follows the stream until the returned function is called. */
function follow(queryClient: QueryClient): () => void {
  let source: EventSource | null = null;
  let reconnect: number | undefined;
  let reload: number | undefined;

  const reloadLists = () => {
    void queryClient.invalidateQueries({ queryKey: queryKeys.devices });
  };
  const reloadSoon = () => {
    reload ??= window.setTimeout(() => {
      reload = undefined;
      reloadLists();
    }, RELOAD_EVERY);
  };

  const apply = (event: DeviceStreamEvent) => {
    // An answer already on its way may be from before this event.
    if (event.type !== "reset" && queryClient.isFetching({ queryKey: queryKeys.devices }) > 0) {
      reloadSoon();
    }
    switch (event.type) {
      case "reset":
        // The stream has just started, or missed something.
        reloadLists();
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
        break;
      case "updated":
        // One no list shows may be new.
        if (!patchDevice(queryClient, event.device.id, () => event.device)) reloadSoon();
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
    close();
  };
}
