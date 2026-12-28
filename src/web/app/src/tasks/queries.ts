// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { queryOptions, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type TaskItem = Schemas["TaskItem"];
export type TaskView = Schemas["TaskView"];
export type TaskKind = Schemas["TaskKindView"];
export type TaskContent = Schemas["TaskContentView"];
export type TaskDocument = Schemas["TaskDocument"];
export type TaskParameter = Schemas["TaskParameter"];
export type TaskSystem = Schemas["TaskSystem"];
export type TaskVersion = Schemas["TaskVersionItem"];
export type SaveTask = Schemas["SaveTask"];
export type TaskSettings = Schemas["TaskSettingsView"];

export const tasksQueryOptions = queryOptions({
  queryKey: [...queryKeys.tasks, "list"],
  queryFn: async (): Promise<TaskItem[]> => unwrap(await api.GET("/api/v1/rmm/tasks")).items,
});

/** One task as it is now, by id or short id. */
export const taskQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.taskDetails, id],
    queryFn: async (): Promise<TaskView> =>
      unwrap(await api.GET("/api/v1/rmm/tasks/{id}", { params: { path: { id } } })),
  });

export const taskVersionsQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.taskVersions, id],
    queryFn: async (): Promise<TaskVersion[]> =>
      unwrap(await api.GET("/api/v1/rmm/tasks/{id}/versions", { params: { path: { id } } })).items,
  });

/** A task as one version has it. That never changes. */
export const taskVersionQueryOptions = (id: string, version: number) =>
  queryOptions({
    queryKey: [...queryKeys.taskVersions, id, version],
    queryFn: async (): Promise<TaskView> =>
      unwrap(
        await api.GET("/api/v1/rmm/tasks/{id}/versions/{version}", {
          params: { path: { id, version } },
        }),
      ),
    staleTime: Infinity,
  });

/** Creates a task, or saves a new version of one (`id`). */
export function useSaveTask() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ id, body }: { id: string | null; body: SaveTask }): Promise<TaskView> =>
      unwrap(
        id === null
          ? await api.POST("/api/v1/rmm/tasks", { body })
          : await api.PUT("/api/v1/rmm/tasks/{id}", { params: { path: { id } }, body }),
      ),
    onSuccess: async (task) => {
      queryClient.setQueryData(taskQueryOptions(String(task.short_id)).queryKey, task);
      await queryClient.invalidateQueries({ queryKey: queryKeys.tasks });
    },
  });
}

export function useDuplicateTask() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string): Promise<TaskView> =>
      unwrap(await api.POST("/api/v1/rmm/tasks/{id}/duplicate", { params: { path: { id } } })),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: queryKeys.tasks }),
  });
}

export function useDeleteTask() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (id: string): Promise<void> => {
      const { error, response } = await api.DELETE("/api/v1/rmm/tasks/{id}", {
        params: { path: { id } },
      });
      if (!response.ok) throw new ApiProblem(response.status, error);
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.tasks, refetchType: "none" }),
  });
}

/** Makes an old version the newest again. */
export function useRestoreTask() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ id, version }: { id: string; version: number }): Promise<TaskView> =>
      unwrap(
        await api.POST("/api/v1/rmm/tasks/{id}/versions/{version}/restore", {
          params: { path: { id, version } },
        }),
      ),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: queryKeys.tasks }),
  });
}

export const taskSettingsQueryOptions = queryOptions({
  queryKey: queryKeys.taskSettings,
  queryFn: async (): Promise<TaskSettings> => unwrap(await api.GET("/api/v1/rmm/task-settings")),
});

export function useUpdateTaskSettings() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (body: TaskSettings): Promise<TaskSettings> =>
      unwrap(await api.PUT("/api/v1/rmm/task-settings", { body })),
    onSuccess: (saved) => {
      queryClient.setQueryData(queryKeys.taskSettings, saved);
    },
  });
}
