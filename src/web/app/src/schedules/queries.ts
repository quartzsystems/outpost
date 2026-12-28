// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type ScheduledTask = Schemas["ScheduledTaskView"];
export type SaveScheduledTask = Schemas["SaveScheduledTask"];
export type Schedule = Schemas["Schedule"];
export type Firing = Schemas["FiringView"];
export type Weekday = Schemas["DayOfWeek"];

export const scheduledTasksQueryOptions = queryOptions({
  queryKey: [...queryKeys.scheduledTasks, "list"],
  queryFn: async (): Promise<ScheduledTask[]> =>
    unwrap(await api.GET("/api/v1/rmm/scheduled-tasks")).items,
});

export const scheduledTaskQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.scheduledTasks, "detail", id],
    queryFn: async (): Promise<ScheduledTask> =>
      unwrap(await api.GET("/api/v1/rmm/scheduled-tasks/{id}", { params: { path: { id } } })),
  });

export const firingsQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.scheduledTasks, "firings", id],
    queryFn: async (): Promise<Firing[]> =>
      unwrap(
        await api.GET("/api/v1/rmm/scheduled-tasks/{id}/firings", { params: { path: { id } } }),
      ).items,
  });

function useRefresh() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.scheduledTasks }),
      // They say how many scheduled tasks use them.
      queryClient.invalidateQueries({ queryKey: queryKeys.tasks }),
    ]);
}

/** Creates a scheduled task, or changes one (`id`). */
export function useSaveScheduledTask() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async ({
      id,
      body,
    }: {
      id: string | null;
      body: SaveScheduledTask;
    }): Promise<ScheduledTask> =>
      unwrap(
        id === null
          ? await api.POST("/api/v1/rmm/scheduled-tasks", { body })
          : await api.PUT("/api/v1/rmm/scheduled-tasks/{id}", { params: { path: { id } }, body }),
      ),
    onSuccess: refresh,
  });
}

export function usePauseScheduledTask() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async ({ id, paused }: { id: string; paused: boolean }): Promise<ScheduledTask> => {
      const options = { params: { path: { id } } };
      return unwrap(
        paused
          ? await api.POST("/api/v1/rmm/scheduled-tasks/{id}/pause", options)
          : await api.POST("/api/v1/rmm/scheduled-tasks/{id}/resume", options),
      );
    },
    onSettled: refresh,
  });
}

export function useDeleteScheduledTask() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string): Promise<void> => {
      const { error, response } = await api.DELETE("/api/v1/rmm/scheduled-tasks/{id}", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: [...queryKeys.scheduledTasks, "list"] }),
        queryClient.invalidateQueries({ queryKey: queryKeys.tasks }),
      ]),
  });
}
