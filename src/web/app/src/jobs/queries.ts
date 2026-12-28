// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { api, type Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";
import type { TaskKind } from "../tasks/queries";

export type JobView = Schemas["JobView"];
export type JobPage = Schemas["JobPage"];
export type RunView = Schemas["RunView"];
export type RunStatus = Schemas["RunStatusView"];
export type RunCounts = Schemas["RunCountsView"];
export type RunChange = Schemas["RunChange"];
export type RunRow = Schemas["RowResultView"];
export type Target = Schemas["TaskTarget"];
export type TargetSummary = Schemas["TargetSummary"];
export type ParameterInput = Schemas["ParameterInput"];
export type ParameterView = Schemas["ParameterView"];

export type JobResult = "any_failed" | "all_succeeded" | "unfinished";

/** Which jobs; times as the address has them. */
export interface JobFilter {
  q?: string;
  /** The last so many seconds, counted when asked. */
  last?: number;
  from?: string;
  to?: string;
  task_id?: string;
  user_id?: string;
  scheduled?: boolean;
  company_id?: string;
  site_id?: string;
  result?: JobResult;
  kind?: TaskKind;
  offset: number;
  limit: number;
}

export const jobPageQueryOptions = ({ last, ...filter }: JobFilter) =>
  queryOptions({
    queryKey: [...queryKeys.jobPages, { ...filter, last }],
    queryFn: async (): Promise<JobPage> => {
      const from =
        last === undefined ? filter.from : new Date(Date.now() - last * 1000).toISOString();
      return unwrap(
        await api.GET("/api/v1/rmm/jobs", { params: { query: { ...filter, from } } }),
      );
    },
    placeholderData: keepPreviousData,
  });

/** One job, by id or short id. */
export const jobQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.jobDetails, id],
    queryFn: async (): Promise<JobView> =>
      unwrap(await api.GET("/api/v1/rmm/jobs/{id}", { params: { path: { id } } })),
  });

/** Everyone who started a job by hand. */
export const jobStartersQueryOptions = queryOptions({
  queryKey: queryKeys.jobStarters,
  queryFn: async () => unwrap(await api.GET("/api/v1/rmm/jobs/starters")).items,
});

/** Every run of a job on a device the user may see. */
export const jobRunsQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.runs, "job", id],
    queryFn: async (): Promise<RunView[]> =>
      unwrap(await api.GET("/api/v1/rmm/jobs/{id}/runs", { params: { path: { id } } })).items,
  });

/** A page of what ran on a device, the newest first. */
export const deviceRunsQueryOptions = (id: string, offset: number, limit: number) =>
  queryOptions({
    queryKey: [...queryKeys.runs, "device", id, offset, limit],
    queryFn: async (): Promise<RunView[]> =>
      unwrap(
        await api.GET("/api/v1/rmm/devices/{id}/runs", {
          params: { path: { id }, query: { offset, limit } },
        }),
      ).items,
    placeholderData: keepPreviousData,
  });

export const runQueryOptions = (id: string) =>
  queryOptions({
    queryKey: [...queryKeys.runDetails, id],
    queryFn: async (): Promise<RunView> =>
      unwrap(await api.GET("/api/v1/rmm/runs/{id}", { params: { path: { id } } })),
  });

/** What a job for these devices would do. */
export const previewQueryOptions = (task: string | null, target: Target | null) =>
  queryOptions({
    queryKey: [...queryKeys.jobs, "preview", task, target],
    enabled: task !== null && target !== null,
    queryFn: async (): Promise<TargetSummary> => {
      if (task === null || target === null) throw new Error("nothing chosen");
      return unwrap(
        await api.POST("/api/v1/rmm/jobs/preview", { body: { task_id: task, target } }),
      );
    },
    staleTime: 5000,
  });

function useRefresh() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.jobs }),
      queryClient.invalidateQueries({ queryKey: queryKeys.runs }),
      queryClient.invalidateQueries({ queryKey: queryKeys.tasks }),
    ]);
}

export function useRunTask() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (body: Schemas["NewJob"]): Promise<JobView> =>
      unwrap(await api.POST("/api/v1/rmm/jobs", { body })),
    onSuccess: refresh,
  });
}

/** Stops what has not finished of a job. */
export function useCancelJob() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (id: string): Promise<JobView> =>
      unwrap(await api.POST("/api/v1/rmm/jobs/{id}/cancel", { params: { path: { id } } })),
    onSettled: refresh,
  });
}

export function useCancelRun() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async (id: string): Promise<RunView> =>
      unwrap(await api.POST("/api/v1/rmm/runs/{id}/cancel", { params: { path: { id } } })),
    onSettled: refresh,
  });
}

/** Makes a new job for the devices where one failed. */
export function useRunAgain() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: async ({
      id,
      body,
    }: {
      id: string;
      body: Schemas["RunAgain"];
    }): Promise<JobView> =>
      unwrap(
        await api.POST("/api/v1/rmm/jobs/{id}/run-again", { params: { path: { id } }, body }),
      ),
    onSuccess: refresh,
  });
}

/** Runs that are not over. */
export const waiting = (c: RunCounts) => c.queued + c.sent + c.running;
export const failed = (c: RunCounts) => c.failed + c.timed_out;
export const total = (c: RunCounts) =>
  waiting(c) + failed(c) + c.succeeded + c.cancelled + c.expired + c.skipped;

export const isOver = (s: RunStatus) => s !== "queued" && s !== "sent" && s !== "running";

/** Shows runs as they are now wherever they are listed. Whether more than that changed. */
export function patchRuns(queryClient: QueryClient, changes: readonly RunChange[]): boolean {
  const by = new Map(changes.map((c) => [c.id, c]));
  const patched = (run: RunView): RunView => {
    const change = by.get(run.id);
    // What it says may be older than what was loaded since.
    return change === undefined || (isOver(run.status) && !isOver(change.status))
      ? run
      : { ...run, ...change };
  };
  let shown = false as boolean;
  queryClient.setQueriesData<RunView[] | RunView>({ queryKey: queryKeys.runs }, (data) => {
    if (data === undefined) return data;
    if (Array.isArray(data)) {
      if (!data.some((r) => by.has(r.id))) return data;
      shown = true;
      return data.map(patched);
    }
    if (!by.has(data.id)) return data;
    shown = true;
    return patched(data);
  });
  // The rows' results, and how much was printed, come with the run itself; a
  // run no list has may belong into one.
  return !shown || changes.some((c) => isOver(c.status));
}

/** Shows a job's counts as they are now. Whether more than that changed. */
export function patchCounts(queryClient: QueryClient, job: string, counts: RunCounts): boolean {
  let shown = false as boolean;
  const patched = (j: JobView): JobView => {
    if (j.id !== job) return j;
    shown = true;
    return { ...j, counts };
  };
  queryClient.setQueriesData<JobPage>({ queryKey: queryKeys.jobPages }, (page) =>
    page === undefined || !page.items.some((j) => j.id === job)
      ? page
      : { ...page, items: page.items.map(patched) },
  );
  queryClient.setQueriesData<JobView>({ queryKey: queryKeys.jobDetails }, (j) =>
    j === undefined ? j : patched(j),
  );
  return !shown || waiting(counts) === 0;
}
