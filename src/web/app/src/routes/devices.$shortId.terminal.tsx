// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// A page of its own, outside the frame with the sidebar.

import { createFileRoute } from "@tanstack/react-router";
import { requireUser, type AppContext } from "../auth/guards";
import { TerminalPage } from "../terminal/TerminalPage";

export const Route = createFileRoute("/devices/$shortId/terminal")({
  beforeLoad: (args): Promise<AppContext> => requireUser(args),
  component: DeviceTerminal,
});

function DeviceTerminal() {
  const { shortId } = Route.useParams();
  return <TerminalPage shortId={shortId} />;
}
