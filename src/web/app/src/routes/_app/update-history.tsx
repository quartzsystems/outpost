// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { updateHistorySearch } from "../../patching/search";
import { UpdateHistoryPage } from "../../patching/UpdateHistoryPage";

export const Route = createFileRoute("/_app/update-history")({
  staticData: { crumb: "Update History" },
  validateSearch: updateHistorySearch,
  component: UpdateHistoryPage,
});
