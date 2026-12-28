// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { historySearch } from "../../../jobs/historySearch";
import { TaskHistoryPage } from "../../../jobs/TaskHistoryPage";

export const Route = createFileRoute("/_app/task-history/")({
  validateSearch: historySearch,
  component: TaskHistoryPage,
});
