// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { BlankPage } from "../../components/BlankPage";

export const Route = createFileRoute("/_app/dashboard")({
  staticData: { crumb: "Dashboard" },
  component: () => <BlankPage title="Dashboard" />,
});
