// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Alert,
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Text,
  Tooltip,
} from "@mantine/core";
import { IconAlertCircle, IconPencil, IconPlus, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { PolicyPicker } from "../policies/PolicyPicker";
import { companyPoliciesQueryOptions } from "../policies/queries";
import { CompanyPage, useCurrentCompany } from "./CompanyPage";
import { DeleteSiteModal } from "./DeleteSiteModal";
import type { CompanyDetail } from "./queries";
import { SiteModal } from "./SiteModal";
import { sitesQueryOptions, type SiteView } from "./sitesQueries";

/** A company's sites: where its devices are. */
export function SitesPage() {
  const company = useCurrentCompany().data;
  return (
    <CompanyPage title="Sites">{company !== undefined && <Sites company={company} />}</CompanyPage>
  );
}

function address(s: SiteView): string {
  const region = [s.region, s.postal_code].filter(Boolean).join(" ");
  return [s.address_1, s.address_2, s.city, region, s.country].filter(Boolean).join(", ");
}

function Sites({ company }: { company: CompanyDetail }) {
  const mayEdit = useCan("companies.edit");
  const canEdit = mayEdit && company.archived_at === null;
  const sites = useQuery(sitesQueryOptions(company.id));
  const policies = useQuery(companyPoliciesQueryOptions(company.id));
  const [editing, setEditing] = useState<SiteView | "new" | null>(null);
  const [deleting, setDeleting] = useState<SiteView | null>(null);

  const columns: Column<SiteView>[] = [
    {
      key: "name",
      header: "Name",
      sortValue: (s) => s.name,
      render: (s) => (
        <Group gap="xs" wrap="nowrap">
          <Text size="sm" fw={500} truncate>
            {s.name}
          </Text>
          {s.is_primary && (
            <Badge variant="light" color="gray" size="sm" style={{ flex: "none" }}>
              Primary
            </Badge>
          )}
        </Group>
      ),
    },
    { key: "address", header: "Address", sortValue: address, render: address },
    {
      key: "devices",
      header: "Devices",
      width: "8rem",
      sortValue: (s) => s.device_count,
      render: (s) => s.device_count,
    },
    {
      key: "policy",
      header: "Policy",
      render: (s) => {
        const policy = policies.data?.sites.find((p) => p.site_id === s.id)?.policy;
        return policy === undefined ? null : (
          <PolicyPicker
            target={{ kind: "site", id: s.id }}
            policy={policy}
            label={`Policy of ${s.name}`}
            disabled={company.archived_at !== null}
          />
        );
      },
    },
    ...(canEdit
      ? [
          {
            key: "actions",
            header: "Actions",
            align: "right" as const,
            width: "7rem",
            render: (s: SiteView) => (
              <Group gap={4} justify="flex-end" wrap="nowrap">
                <Tooltip label="Edit" openDelay={400}>
                  <ActionIcon
                    variant="subtle"
                    color="gray"
                    aria-label={`Edit ${s.name}`}
                    onClick={() => {
                      setEditing(s);
                    }}
                  >
                    <IconPencil aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                </Tooltip>
                <Tooltip label="Delete" openDelay={400}>
                  <ActionIcon
                    variant="subtle"
                    color="red"
                    aria-label={`Delete ${s.name}`}
                    onClick={() => {
                      setDeleting(s);
                    }}
                  >
                    <IconTrash aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                </Tooltip>
              </Group>
            ),
          },
        ]
      : []),
  ];

  return (
    <>
      {canEdit && (
        <Group>
          <Button
            leftSection={<IconPlus aria-hidden size="1rem" />}
            onClick={() => {
              setEditing("new");
            }}
          >
            New Site
          </Button>
        </Group>
      )}
      {sites.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading sites" />
        </Center>
      )}
      {sites.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The sites could not be loaded. {sites.error.message}
        </Alert>
      )}
      {sites.data?.length === 0 && (
        <Text size="sm" c="dimmed">
          No sites yet. Every device belongs to a site.
        </Text>
      )}
      {sites.data !== undefined && sites.data.length > 0 && (
        <DataTable
          id="sites"
          label="Sites"
          columns={columns}
          rows={sites.data}
          rowKey={(s) => s.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <SiteModal
        company={company.id}
        site={editing}
        onClose={() => {
          setEditing(null);
        }}
      />
      <DeleteSiteModal
        company={company.id}
        site={deleting}
        onClose={() => {
          setDeleting(null);
        }}
      />
    </>
  );
}
