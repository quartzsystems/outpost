// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute, Outlet } from "@tanstack/react-router";
import { JobCrumb } from "../../../../jobs/currentJob";

export const Route = createFileRoute("/_app/task-history/$shortId")({
  staticData: { crumb: JobCrumb },
  component: Outlet,
});
