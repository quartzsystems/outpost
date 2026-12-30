// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Anchor,
  Button,
  Center,
  Checkbox,
  Group,
  Loader,
  Modal,
  Select,
  Stack,
  Text,
  TextInput,
} from "@mantine/core";
import { IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import { DataTable, type Column } from "../components/DataTable";
import { SaveError } from "../policies/PolicyFields";
import { PoliciesTabs } from "../policies/PoliciesTabs";
import { PackagePicker } from "./PackagePicker";
import {
  packagesQueryOptions,
  sitePackagesQueryOptions,
  useAssignPackage,
  type SitePackage,
} from "./queries";

const COLUMNS: Column<SitePackage>[] = [
  {
    key: "company",
    header: "Company",
    sortValue: (s) => s.company_name,
    render: (s) => (
      <Anchor
        size="sm"
        truncate
        display="block"
        renderRoot={(props) => (
          <Link
            to="/companies/$shortId"
            params={{ shortId: String(s.company_short_id) }}
            {...props}
          />
        )}
      >
        {s.company_name}
      </Anchor>
    ),
  },
  { key: "site", header: "Site", sortValue: (s) => s.site_name, render: (s) => s.site_name },
  {
    key: "devices",
    header: "Devices",
    width: "7rem",
    sortValue: (s) => s.devices,
    render: (s) => s.devices,
  },
  {
    key: "package",
    header: "Package",
    // Those without one of their own together, after the others.
    sortValue: (s) => (s.is_default ? "\uffff" : s.package.name),
    render: (s) => <PackagePicker site={s} />,
  },
];

/** Every site and its package: where packages are given to sites. */
export function AssignmentsPage() {
  const canAssign = useCan("policies.manage");
  const sites = useQuery(sitePackagesQueryOptions());
  const remove = useAssignPackage();
  const [search, setSearch] = useState("");
  const [company, setCompany] = useState<string | null>(null);
  const [without, setWithout] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [assigning, setAssigning] = useState(false);

  const all = sites.data ?? [];
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const rows = all.filter((s) => {
    const text = `${s.company_name} ${s.site_name}`.toLowerCase();
    return (
      (company === null || s.company_id === company) &&
      (!without || s.is_default) &&
      words.every((w) => text.includes(w))
    );
  });
  // What a filter hides is not acted on.
  const chosen = rows.filter((s) => selected.has(s.site_id));
  const companies = new Map(all.map((s) => [s.company_id, s.company_name]));

  const select: Column<SitePackage> = {
    key: "select",
    header: "Select",
    width: "3rem",
    resizable: false,
    headerContent: (
      <Checkbox
        aria-label="Select all shown"
        checked={rows.length > 0 && chosen.length === rows.length}
        indeterminate={chosen.length > 0 && chosen.length < rows.length}
        onChange={() => {
          setSelected(
            chosen.length === rows.length ? new Set() : new Set(rows.map((s) => s.site_id)),
          );
        }}
      />
    ),
    render: (s) => (
      <Checkbox
        aria-label={`Select ${s.site_name} of ${s.company_name}`}
        checked={selected.has(s.site_id)}
        onChange={() => {
          const next = new Set(selected);
          if (!next.delete(s.site_id)) next.add(s.site_id);
          setSelected(next);
        }}
      />
    ),
  };

  return (
    <PoliciesTabs tab="assignments">
      <Group justify="space-between">
        <Counts
          total={all.length}
          filtered={rows.length === all.length ? 0 : rows.length}
          selected={chosen.length}
        />
        {canAssign && (
          <Group gap="sm">
            <Button
              disabled={chosen.length === 0}
              onClick={() => {
                setAssigning(true);
              }}
            >
              Assign Package
            </Button>
            <Button
              variant="default"
              disabled={chosen.length === 0}
              loading={remove.isPending}
              onClick={() => {
                remove.mutate(
                  { sites: chosen.map((s) => s.site_id), package: null },
                  {
                    onSuccess: () => {
                      setSelected(new Set());
                    },
                  },
                );
              }}
            >
              Remove Package
            </Button>
          </Group>
        )}
      </Group>
      <Group gap="sm">
        <TextInput
          aria-label="Search sites"
          placeholder="Search by company or site"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          w="22rem"
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
          }}
        />
        <Select
          aria-label="Company"
          placeholder="Any company"
          w="16rem"
          searchable
          clearable
          nothingFoundMessage="No companies found"
          data={[...companies].map(([value, label]) => ({ value, label }))}
          value={company}
          onChange={setCompany}
        />
        <Checkbox
          label="Without a package"
          checked={without}
          onChange={(e) => {
            setWithout(e.currentTarget.checked);
          }}
        />
      </Group>
      <Text size="sm" c="dimmed">
        A site without a package of its own uses the default one.
      </Text>
      {sites.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading sites" />
        </Center>
      )}
      <SaveError error={sites.error ?? remove.error} />
      {sites.data !== undefined && rows.length === 0 && (
        <Text size="sm" c="dimmed">
          {all.length === 0 ? "No sites yet." : "No sites match."}
        </Text>
      )}
      {rows.length > 0 && (
        <DataTable
          id="assignments"
          label="Assignments"
          columns={canAssign ? [select, ...COLUMNS] : COLUMNS}
          rows={rows}
          rowKey={(s) => s.site_id}
          defaultSort={{ key: "company", direction: "asc" }}
        />
      )}
      <Modal
        opened={assigning}
        onClose={() => {
          setAssigning(false);
        }}
        title="Assign Package"
        centered
      >
        {assigning && (
          <Assign
            sites={chosen}
            onClose={() => {
              setAssigning(false);
            }}
            onDone={() => {
              setAssigning(false);
              setSelected(new Set());
            }}
          />
        )}
      </Modal>
    </PoliciesTabs>
  );
}

/** Gives one package to all of the sites. */
function Assign({
  sites,
  onClose,
  onDone,
}: {
  sites: readonly SitePackage[];
  onClose: () => void;
  onDone: () => void;
}) {
  const packages = useQuery(packagesQueryOptions);
  const assign = useAssignPackage();
  const [chosen, setChosen] = useState<string | null>(null);
  return (
    <Stack gap="md">
      <SaveError error={packages.error ?? assign.error} />
      <Text size="sm">
        {sites.length === 1
          ? `For ${sites[0]?.site_name ?? ""} of ${sites[0]?.company_name ?? ""}.`
          : `For ${String(sites.length)} sites. It replaces the package they have.`}
      </Text>
      <Select
        label="Package"
        placeholder="Choose a package"
        searchable
        nothingFoundMessage="No packages found"
        data={(packages.data ?? []).map((p) => ({ value: p.id, label: p.name }))}
        value={chosen}
        onChange={setChosen}
      />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={chosen === null}
          loading={assign.isPending}
          onClick={() => {
            assign.mutate(
              { sites: sites.map((s) => s.site_id), package: chosen },
              { onSuccess: onDone },
            );
          }}
        >
          Assign
        </Button>
      </Group>
    </Stack>
  );
}
