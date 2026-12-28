// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Outlet, createFileRoute } from "@tanstack/react-router";
import { RequirePermission } from "../../auth/guards";
import { SettingsLayout } from "../../layout/SettingsLayout";

// Every settings page is below /settings, beside the list of them. The
// permission check covers them all.
export const Route = createFileRoute("/_app/settings")({
  staticData: { crumb: "Settings" },
  component: () => (
    <RequirePermission permission="admin.access">
      <SettingsLayout>
        <Outlet />
      </SettingsLayout>
    </RequirePermission>
  ),
});
