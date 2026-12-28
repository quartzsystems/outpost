// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Loader, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { CompanyPage, useCurrentCompany } from "../companies/CompanyPage";
import type { CompanyDetail } from "../companies/queries";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { DataTable } from "../components/DataTable";
import { PolicyPicker } from "./PolicyPicker";
import { companyPoliciesQueryOptions, type AssignTarget, type InheritedPolicy } from "./queries";

/** A company's page of policies: its own, and each site's. */
export function CompanyPoliciesPage() {
  const company = useCurrentCompany().data;
  return (
    <CompanyPage title="Policies">
      {company !== undefined && <Policies company={company} />}
    </CompanyPage>
  );
}

interface Row {
  target: Extract<AssignTarget, { id: string }>;
  name: string;
  policy: InheritedPolicy;
}

const FROM = {
  device: "",
  site: "Assigned to this site",
  company: "From the company",
  default: "The default",
} as const;

function Policies({ company }: { company: CompanyDetail }) {
  const policies = useQuery(companyPoliciesQueryOptions(company.id));
  const sites = useQuery(sitesQueryOptions(company.id));
  const error = policies.error ?? sites.error;
  if (error !== null) {
    return (
      <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
        The policies could not be loaded. {error.message}
      </Alert>
    );
  }
  if (policies.data === undefined || sites.data === undefined) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading policies" />
      </Center>
    );
  }
  const bySite = new Map(policies.data.sites.map((s) => [s.site_id, s.policy]));
  const rows: Row[] = [
    {
      target: { kind: "company", id: company.id },
      name: company.name,
      policy: policies.data.company,
    },
    ...sites.data.flatMap((s): Row[] => {
      const policy = bySite.get(s.id);
      return policy === undefined
        ? []
        : [{ target: { kind: "site", id: s.id }, name: s.name, policy }];
    }),
  ];
  return (
    <Stack gap="md">
      <Text size="sm" c="dimmed">
        A device has one policy, the nearest: its own, else its site&rsquo;s, else its
        company&rsquo;s, else the default.
      </Text>
      <DataTable
        id="company-policies"
        label="Policies"
        rows={rows}
        rowKey={(r) => r.target.id}
        columns={[
          {
            key: "name",
            header: "Applies To",
            render: (r) => (
              <Text size="sm" fw={r.target.kind === "company" ? 500 : undefined} truncate>
                {r.name}
              </Text>
            ),
          },
          {
            key: "kind",
            header: "Level",
            width: "8rem",
            render: (r) => (r.target.kind === "company" ? "Company" : "Site"),
          },
          {
            key: "policy",
            header: "Policy",
            render: (r) => (
              <PolicyPicker
                target={r.target}
                policy={r.policy}
                label={`Policy of ${r.name}`}
                disabled={company.archived_at !== null}
              />
            ),
          },
          {
            key: "from",
            header: "Where It Comes From",
            render: (r) =>
              r.target.kind === "company" && r.policy.source === "company"
                ? "Assigned to this company"
                : FROM[r.policy.source],
          },
        ]}
      />
    </Stack>
  );
}
