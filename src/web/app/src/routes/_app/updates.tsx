// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { usePageTitle } from "../../components/usePageTitle";
import { updateSearch } from "../../patching/search";
import { UpdateList } from "../../patching/UpdateList";

export const Route = createFileRoute("/_app/updates")({
  staticData: { crumb: "Updates" },
  validateSearch: updateSearch,
  component: UpdatesPage,
});

function UpdatesPage() {
  usePageTitle("Updates");
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  return (
    <UpdateList
      search={search}
      onSearch={(change) => {
        void navigate({ search: (prev) => ({ ...prev, ...change }), replace: true });
      }}
    />
  );
}
