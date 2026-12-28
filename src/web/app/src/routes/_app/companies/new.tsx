// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Loader, Stack, Title } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { IconAlertCircle } from "@tabler/icons-react";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useAllCompanies, useCan } from "../../../auth/guards";
import { NotAuthorizedPage } from "../../../components/NotAuthorizedPage";
import { usePageTitle } from "../../../components/usePageTitle";
import { CompanyForm } from "../../../companies/CompanyForm";
import { statusesQueryOptions, typesQueryOptions } from "../../../companies/queries";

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
  const types = useQuery({ ...typesQueryOptions, enabled: allowed });
  const statuses = useQuery({ ...statusesQueryOptions, enabled: allowed });
  if (!allowed) return <NotAuthorizedPage />;
  const error = types.error ?? statuses.error;

  return (
    <Stack gap="md">
      <Title order={1}>New Company</Title>
      {error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
          The form could not be loaded. {error.message}
        </Alert>
      )}
      {error === null && (types.data === undefined || statuses.data === undefined) && (
        <Center py="xl" maw="40rem">
          <Loader size="sm" aria-label="Loading" />
        </Center>
      )}
      {types.data !== undefined && statuses.data !== undefined && (
        <CompanyForm
          company={null}
          types={types.data}
          statuses={statuses.data}
          onDone={() => {
            void navigate({ to: "/companies" });
          }}
        />
      )}
    </Stack>
  );
}
