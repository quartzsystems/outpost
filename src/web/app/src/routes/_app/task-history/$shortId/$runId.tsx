// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { RunCrumb } from "../../../../jobs/currentJob";
import { RunPage } from "../../../../jobs/RunPage";

export const Route = createFileRoute("/_app/task-history/$shortId/$runId")({
  staticData: { crumb: RunCrumb },
  component: RunPage,
});
