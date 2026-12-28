// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { NotAuthorizedPage } from "../../../components/NotAuthorizedPage";
import type { TaskKind } from "../../../tasks/queries";
import { NewTaskPage } from "../../../tasks/TaskPage";
import { useCanManageTasks } from "../../../tasks/useCanManageTasks";
import { KINDS } from "../../../tasks/words";

export const Route = createFileRoute("/_app/tasks/new")({
  staticData: { crumb: "New Task" },
  validateSearch: (search: Record<string, unknown>): { kind: TaskKind } => ({
    kind: KINDS.find((k) => k === search.kind) ?? "editor",
  }),
  component: NewTask,
});

function NewTask() {
  const { kind } = Route.useSearch();
  return useCanManageTasks() ? <NewTaskPage kind={kind} /> : <NotAuthorizedPage />;
}
