// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute, redirect } from "@tanstack/react-router";

// Where a package's page was before packages moved beside the policies.
export const Route = createFileRoute("/_app/packages/$shortId")({
  beforeLoad: ({ params }) => {
    // eslint-disable-next-line @typescript-eslint/only-throw-error -- the router's control flow
    throw redirect({ to: "/policies/packages/$shortId", params, replace: true });
  },
});
