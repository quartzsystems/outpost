// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";

export type RemoteSessionView = Schemas["RemoteSessionView"];
export type RemoteSessionDetail = Schemas["RemoteSessionDetail"];
export type RemoteSessionEvent = Schemas["RemoteSessionEvent"];
export type NewRemoteSession = Schemas["NewRemoteSession"];

/** Who had a remote desktop session with a device, the newest first. */
export const remoteSessionsQueryOptions = (device: string) =>
  queryOptions({
    queryKey: [...queryKeys.remoteSessions, "device", device],
    queryFn: async (): Promise<RemoteSessionView[]> => {
      const { data, error, response } = await api.GET("/api/v1/remote/devices/{id}/sessions", {
        params: { path: { id: device } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data.items;
    },
    // Of one whose viewer never comes there is no event.
    refetchInterval: ({ state: { data } }) =>
      data?.some((s) => s.ended_at === null) === true ? 10_000 : false,
  });

/** One session, with what was used in it. */
export const remoteSessionQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.remoteSessions, "one", id],
    queryFn: async (): Promise<RemoteSessionDetail> => {
      const { data, error, response } = await api.GET("/api/v1/remote/sessions/{id}", {
        params: { path: { id } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
  });

/** Starts a session; its link opens the viewer. */
export function useStartRemoteSession() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (device: string): Promise<NewRemoteSession> => {
      const { data, error, response } = await api.POST("/api/v1/remote/devices/{id}/sessions", {
        params: { path: { id: device } },
      });
      if (data === undefined) throw new ApiProblem(response.status, error);
      return data;
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.remoteSessions }),
  });
}

/** Ends a session, one's own or somebody else's. */
export function useEndRemoteSession() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string) => {
      const { error, response } = await api.DELETE("/api/v1/remote/sessions/{id}", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.remoteSessions }),
  });
}
