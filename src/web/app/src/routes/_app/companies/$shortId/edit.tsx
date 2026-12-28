// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Loader } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { IconAlertCircle } from "@tabler/icons-react";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { ApiProblem } from "../../../../api/problem";
import { RequirePermission } from "../../../../auth/guards";
import { CompanyForm } from "../../../../companies/CompanyForm";
import { CompanyPage } from "../../../../companies/CompanyPage";
import {
  companyQueryOptions,
  statusesQueryOptions,
  typesQueryOptions,
} from "../../../../companies/queries";

export const Route = createFileRoute("/_app/companies/$shortId/edit")({
  staticData: { crumb: "Edit Company" },
  component: () => (
    <RequirePermission permission="companies.edit">
      <EditCompanyPage />
    </RequirePermission>
  ),
});

function EditCompanyPage() {
  const navigate = useNavigate();
  const { shortId } = Route.useParams();
  const company = useQuery(companyQueryOptions(shortId));
  const types = useQuery(typesQueryOptions);
  const statuses = useQuery(statusesQueryOptions);
  const error = company.error ?? types.error ?? statuses.error;
  const missing = error instanceof ApiProblem && (error.status === 404 || error.status === 403);
  const archived = company.data !== undefined && company.data.archived_at !== null;

  return (
    <CompanyPage title="Edit Company">
      {missing && (
        <Alert color="yellow" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
          There is no such company, or you cannot access it.
        </Alert>
      )}
      {error !== null && !missing && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
          The company could not be loaded. {error.message}
        </Alert>
      )}
      {archived && (
        <Alert color="yellow" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
          This company is archived and can no longer be changed.
        </Alert>
      )}
      {error === null &&
        (company.data === undefined || types.data === undefined || statuses.data === undefined) && (
          <Center py="xl" maw="40rem">
            <Loader size="sm" aria-label="Loading" />
          </Center>
        )}
      {company.data !== undefined &&
        !archived &&
        types.data !== undefined &&
        statuses.data !== undefined && (
          <CompanyForm
            company={company.data}
            types={types.data}
            statuses={statuses.data}
            onDone={() => {
              void navigate({ to: "/companies/$shortId", params: { shortId } });
            }}
          />
        )}
    </CompanyPage>
  );
}
