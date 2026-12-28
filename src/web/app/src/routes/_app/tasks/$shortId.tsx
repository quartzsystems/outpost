// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { TaskCrumb } from "../../../tasks/currentTask";
import { TaskPage } from "../../../tasks/TaskPage";

export const Route = createFileRoute("/_app/tasks/$shortId")({
  staticData: { crumb: TaskCrumb },
  component: TaskPage,
});
