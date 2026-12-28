// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Badge, Center, Group, Loader, Stack, Title } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { createFileRoute, Outlet, useMatches } from "@tanstack/react-router";
import { ApiProblem } from "../../../../api/problem";
import { usePageTitle } from "../../../../components/usePageTitle";
import { CompanyAvatar } from "../../../../companies/CompanyAvatar";
import {
  CompanyCrumb,
  useCurrentCompany,
} from "../../../../companies/CompanyPage";

// One company: its name on top, its pages below, with the company
// sidebar. Opening any of them counts as opening the company.
export const Route = createFileRoute("/_app/companies/$shortId")({
  staticData: { sidebar: "company", crumb: CompanyCrumb },
  component: CompanyLayout,
});

function CompanyLayout() {
  const query = useCurrentCompany();
  const header = useMatches({
    select: (matches) => !matches.some((m) => m.staticData.companyHeader === false),
  });
  const error = query.error;
  const missing = error instanceof ApiProblem && (error.status === 404 || error.status === 403);

  if (query.data === undefined) {
    return (
      <>
        {error === null ? (
          <Center py="xl">
            <Loader size="sm" aria-label="Loading company" />
          </Center>
        ) : (
          <Unavailable missing={missing} message={error.message} />
        )}
      </>
    );
  }
  const company = query.data;
  if (!header) return <Outlet />;
  return (
    <Stack gap="lg">
      <Group gap="md" wrap="nowrap">
        <CompanyAvatar name={company.name} logoUrl={company.logo_url} size="2.5rem" />
        <Title order={1}>{company.name}</Title>
        {company.archived_at !== null && (
          <Badge color="gray" variant="light">
            Archived
          </Badge>
        )}
      </Group>
      <Outlet />
    </Stack>
  );
}

function Unavailable({ missing, message }: { missing: boolean; message: string }) {
  usePageTitle("Company");
  return missing ? (
    <Alert color="yellow" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
      There is no such company, or you cannot access it.
    </Alert>
  ) : (
    <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
      The company could not be loaded. {message}
    </Alert>
  );
}
