// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute, redirect } from "@tanstack/react-router";

/** The list of companies is Clients; a company's own pages are below here. */
export const Route = createFileRoute("/_app/companies/")({
  beforeLoad: () => {
    // eslint-disable-next-line @typescript-eslint/only-throw-error -- the router's control flow
    throw redirect({ to: "/clients", replace: true });
  },
});
