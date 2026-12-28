// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute, redirect } from "@tanstack/react-router";
import { adminPagesFor } from "../../../admin/pages";

// The Settings crumb leads here; the section opens on the first page the user may
// see (Users for administrators).
export const Route = createFileRoute("/_app/settings/")({
  beforeLoad: ({ context }) => {
    const first = adminPagesFor(context.permissions)[0];
    if (first !== undefined) {
      // eslint-disable-next-line @typescript-eslint/only-throw-error -- the router's control flow
      throw redirect({ to: first.to, replace: true });
    }
  },
});
