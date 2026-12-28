// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the page itself, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { taskQueryOptions } from "./queries";

/** The task of the page being shown, from the address. */
export function useCurrentTask() {
  const { shortId } = useParams({ strict: false });
  return useQuery(taskQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a task: its name. */
export function TaskCrumb(): string {
  return useCurrentTask().data?.name ?? "Task";
}
