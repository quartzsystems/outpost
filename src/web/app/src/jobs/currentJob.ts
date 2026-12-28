// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the pages themselves, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { jobQueryOptions, runQueryOptions } from "./queries";

/** The job of the page being shown, from the address. */
export function useCurrentJob() {
  const { shortId } = useParams({ strict: false });
  return useQuery(jobQueryOptions(shortId ?? ""));
}

/** The run of the page being shown, from the address. */
export function useCurrentRun() {
  const { runId } = useParams({ strict: false });
  return useQuery(runQueryOptions(runId ?? ""));
}

/** The breadcrumb for a job: its task's name. */
export function JobCrumb(): string {
  return useCurrentJob().data?.task_name ?? "Task";
}

/** The breadcrumb for a run: its device's name. */
export function RunCrumb(): string {
  return useCurrentRun().data?.device_name ?? "Device";
}
