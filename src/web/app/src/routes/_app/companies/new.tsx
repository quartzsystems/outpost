// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Stack, Title } from "@mantine/core";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useAllCompanies, useCan } from "../../../auth/guards";
import { NotAuthorizedPage } from "../../../components/NotAuthorizedPage";
import { usePageTitle } from "../../../components/usePageTitle";
import { CompanyForm } from "../../../companies/CompanyForm";

export const Route = createFileRoute("/_app/companies/new")({
  staticData: { crumb: "New Company" },
  component: NewCompanyPage,
});

function NewCompanyPage() {
  usePageTitle("New Company");
  // Creating needs access to every company, the new one included.
  const mayCreate = useCan("companies.create");
  const hasAll = useAllCompanies();
  const allowed = mayCreate && hasAll;
  const navigate = useNavigate();
  if (!allowed) return <NotAuthorizedPage />;

  return (
    <Stack gap="md">
      <Title order={1}>New Company</Title>
      <CompanyForm
        company={null}
        onDone={() => {
          void navigate({ to: "/companies" });
        }}
      />
    </Stack>
  );
}
