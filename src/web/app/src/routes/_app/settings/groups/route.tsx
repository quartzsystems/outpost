// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute, Outlet } from "@tanstack/react-router";
import { RequirePermission } from "../../../../auth/guards";

// Settings / Groups: the list, and the pages to add or edit a group.
export const Route = createFileRoute("/_app/settings/groups")({
  staticData: { crumb: "Groups" },
  component: () => (
    <RequirePermission permission="groups.manage">
      <Outlet />
    </RequirePermission>
  ),
});
