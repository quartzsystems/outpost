// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { createFileRoute } from "@tanstack/react-router";
import { useCompanyPageTitle, useCurrentCompany } from "../../../../companies/CompanyPage";
import { updateSearch } from "../../../../patching/search";
import { UpdateList } from "../../../../patching/UpdateList";

export const Route = createFileRoute("/_app/companies/$shortId/patching")({
  staticData: { crumb: "Patching" },
  validateSearch: updateSearch,
  component: CompanyPatchingPage,
});

function CompanyPatchingPage() {
  useCompanyPageTitle("Patching");
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const company = useCurrentCompany().data;
  return company === undefined ? null : (
    <UpdateList
      companyId={company.id}
      search={search}
      onSearch={(change) => {
        void navigate({ search: (prev) => ({ ...prev, ...change }), replace: true });
      }}
    />
  );
}
