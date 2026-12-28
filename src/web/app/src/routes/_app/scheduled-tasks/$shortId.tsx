// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { EntryCrumb } from "../../../schedules/currentEntry";
import { ScheduledTaskPage } from "../../../schedules/ScheduledTaskPage";

export const Route = createFileRoute("/_app/scheduled-tasks/$shortId")({
  staticData: { crumb: EntryCrumb },
  component: ScheduledTaskPage,
});
