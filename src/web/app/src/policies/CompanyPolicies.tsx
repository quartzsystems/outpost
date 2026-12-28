// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Center, Loader, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import type { Schemas } from "../api/client";
import { CompanyPage, useCurrentCompany } from "../companies/CompanyPage";
import type { CompanyDetail } from "../companies/queries";
import { DataTable, type Column } from "../components/DataTable";
import { PackagePicker } from "../packages/PackagePicker";
import {
  packagesQueryOptions,
  sitePackagesQueryOptions,
  type PackageView,
  type SitePackage,
} from "../packages/queries";
import { SaveError } from "./PolicyFields";
import { PolicyLink } from "./PolicyLink";
import { policiesQueryOptions } from "./queries";

/** A company's page of policies: the package of each site, and what it brings. */
export function CompanyPoliciesPage() {
  const company = useCurrentCompany().data;
  return (
    <CompanyPage title="Policies">
      {company !== undefined && <Policies company={company} />}
    </CompanyPage>
  );
}

function Policies({ company }: { company: CompanyDetail }) {
  const sites = useQuery(sitePackagesQueryOptions(company.id));
  const packages = useQuery(packagesQueryOptions);
  const policies = useQuery(policiesQueryOptions);
  const usual = policies.data?.find((p) => p.is_default) ?? null;

  const inEffect = (
    key: string,
    header: string,
    of: (p: PackageView) => Schemas["NamedView"] | null,
  ): Column<SitePackage> => ({
    key,
    header,
    render: (s) => {
      const found = packages.data?.find((p) => p.id === s.package.id);
      if (found === undefined) return null;
      const policy = of(found);
      return policy === null ? (
        <Text size="sm" c="dimmed">
          None
        </Text>
      ) : (
        <PolicyLink policy={policy} />
      );
    },
  });

  return (
    <Stack gap="md">
      <Text size="sm" c="dimmed">
        Each site has one package, and its devices take their policies from it.
      </Text>
      <SaveError error={sites.error ?? packages.error ?? policies.error} />
      {sites.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading policies" />
        </Center>
      )}
      {sites.data?.length === 0 && (
        <Text size="sm" c="dimmed">
          No sites yet.
        </Text>
      )}
      {sites.data !== undefined && sites.data.length > 0 && (
        <DataTable
          id="company-policies"
          label="Policies"
          rows={sites.data}
          rowKey={(s) => s.site_id}
          columns={[
            {
              key: "site",
              header: "Site",
              render: (s) => (
                <Text size="sm" fw={500} truncate>
                  {s.site_name}
                </Text>
              ),
            },
            {
              key: "package",
              header: "Package",
              render: (s) => <PackagePicker site={s} disabled={company.archived_at !== null} />,
            },
            inEffect("endpoint", "Endpoint Policy", (p) => p.endpoint_policy ?? usual),
            inEffect("desktop", "Desktop Updates Policy", (p) => p.desktop_policy),
            inEffect("server", "Server Updates Policy", (p) => p.server_policy),
          ]}
        />
      )}
    </Stack>
  );
}
