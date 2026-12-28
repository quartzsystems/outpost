// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, MultiSelect, SegmentedControl, Select, Stack, Text } from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { companiesQueryOptions } from "../admin/companiesQuery";
import { useAllCompanies } from "../auth/guards";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { devicePageQueryOptions, deviceQueryOptions, type DeviceView } from "../devices/queries";
import { groupsQueryOptions } from "../groups/queries";
import type { TargetValue } from "./target";
import { devicesText } from "./words";

/** More than this many are not named one by one. */
const NAMED = 50;

/** The devices a task is to run on: chosen ones, a site, a company, a group, or all. */
export function TargetFields({
  value,
  onChange,
  disabled = false,
}: {
  value: TargetValue;
  onChange: (value: TargetValue) => void;
  disabled?: boolean;
}) {
  const everywhere = useAllCompanies();
  const companies = useQuery({
    ...companiesQueryOptions,
    enabled: value.kind === "company" || value.kind === "site",
  });
  const company = (
    <Select
      label="Company"
      placeholder="Choose a company"
      searchable
      allowDeselect={false}
      disabled={disabled}
      data={(companies.data ?? [])
        .filter((c) => c.archived_at === null || c.id === value.company)
        .map((c) => ({ value: c.id, label: c.name }))}
      value={value.company}
      onChange={(id) => {
        onChange({ ...value, company: id, site: null });
      }}
    />
  );
  return (
    <Stack gap="sm">
      <Stack gap={4}>
        <Text size="sm" fw={500}>
          Run On
        </Text>
        <SegmentedControl
          aria-label="Run on"
          w="fit-content"
          disabled={disabled}
          data={[
            { value: "devices", label: "Devices" },
            { value: "site", label: "Site" },
            { value: "company", label: "Company" },
            { value: "group", label: "Group" },
            ...(everywhere || value.kind === "all"
              ? [{ value: "all" as const, label: "All Devices" }]
              : []),
          ]}
          value={value.kind}
          onChange={(kind) => {
            onChange({ ...value, kind });
          }}
        />
      </Stack>
      {value.kind === "devices" && (
        <DevicePicker
          disabled={disabled}
          value={value.devices}
          onChange={(devices) => {
            onChange({ ...value, devices });
          }}
        />
      )}
      {value.kind === "company" && company}
      {value.kind === "group" && (
        <GroupPicker value={value} onChange={onChange} disabled={disabled} />
      )}
      {value.kind === "site" && (
        <SitePicker value={value} onChange={onChange} disabled={disabled} company={company} />
      )}
    </Stack>
  );
}

function GroupPicker({
  value,
  onChange,
  disabled,
}: {
  value: TargetValue;
  onChange: (value: TargetValue) => void;
  disabled: boolean;
}) {
  const everywhere = useAllCompanies();
  const groups = useQuery(groupsQueryOptions);
  return (
    <Select
      label="Group"
      description="Whoever is in it when the task starts."
      placeholder="Choose a group"
      searchable
      allowDeselect={false}
      disabled={disabled}
      nothingFoundMessage="No groups found"
      // One of all companies reaches further than some users do.
      data={(groups.data ?? [])
        .filter((g) => everywhere || g.scope.kind !== "all" || g.id === value.group)
        .map((g) => ({ value: g.id, label: g.name }))}
      value={value.group}
      onChange={(group) => {
        onChange({ ...value, group });
      }}
    />
  );
}

function SitePicker({
  value,
  onChange,
  disabled,
  company,
}: {
  value: TargetValue;
  onChange: (value: TargetValue) => void;
  disabled: boolean;
  company: ReactNode;
}) {
  const sites = useQuery({
    ...sitesQueryOptions(value.company ?? ""),
    enabled: value.company !== null,
  });
  return (
    <>
      {company}
      <Select
        label="Site"
        placeholder={value.company === null ? "Choose a company first" : "Choose a site"}
        searchable
        allowDeselect={false}
        disabled={disabled || value.company === null}
        data={(sites.data ?? []).map((s) => ({ value: s.id, label: s.name }))}
        value={value.site}
        onChange={(site) => {
          onChange({ ...value, site });
        }}
      />
    </>
  );
}

const option = (d: DeviceView) => ({ value: d.id, label: `${d.name} (${d.company.name})` });

/** Devices found by name. */
export function DevicePicker({
  value,
  onChange,
  disabled = false,
  companyId,
  fits = () => true,
}: {
  value: readonly string[];
  onChange: (devices: string[]) => void;
  disabled?: boolean;
  /** Offers only this company's devices. */
  companyId?: string;
  /** Which of the devices found are offered. */
  fits?: (device: DeviceView) => boolean;
}) {
  const [search, setSearch] = useState("");
  const [q] = useDebouncedValue(search.trim(), 250);
  const many = value.length > NAMED;
  const found = useQuery({
    ...devicePageQueryOptions({
      ...(companyId === undefined ? {} : { company_id: companyId }),
      q,
      sort: "name",
      order: "asc",
      offset: 0,
      limit: 50,
    }),
    enabled: !many,
  });
  const chosen = useQueries({
    queries: (many ? [] : value).map((id) => deviceQueryOptions(id)),
  });
  if (many) {
    return (
      <Group gap="sm">
        <Text size="sm">{devicesText(value.length)}</Text>
        {!disabled && (
          <Button
            variant="default"
            size="xs"
            onClick={() => {
              onChange([]);
            }}
          >
            Choose Others
          </Button>
        )}
      </Group>
    );
  }
  const options = new Map((found.data?.items ?? []).filter(fits).map((d) => [d.id, option(d)]));
  for (const [i, id] of value.entries()) {
    const device = chosen[i]?.data;
    options.set(id, device === undefined ? { value: id, label: "…" } : option(device));
  }
  return (
    <MultiSelect
      label="Devices"
      placeholder={value.length === 0 ? "Search by name" : undefined}
      searchable
      hidePickedOptions
      disabled={disabled}
      nothingFoundMessage={found.isPending ? "Searching…" : "No devices found"}
      data={[...options.values()]}
      // The server has searched already, over more than what is listed.
      filter={({ options: all }) => all}
      searchValue={search}
      onSearchChange={setSearch}
      value={[...value]}
      onChange={onChange}
    />
  );
}
