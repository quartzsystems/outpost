// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Group,
  MultiSelect,
  Pagination,
  Select,
  Stack,
  Switch,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { useDebouncedCallback } from "@mantine/hooks";
import { IconDownload, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { PlaceFields } from "../components/PlaceFields";
import { Pending } from "../components/States";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import {
  classificationColumn,
  companyColumn,
  deviceColumn,
  installedByColumn,
  kbColumn,
  selectColumn,
  severityColumn,
  siteColumn,
  statusColumn,
  titleColumn,
} from "./columns";
import { InstallModal } from "./InstallModal";
import {
  groupedUpdatesQueryOptions,
  updatePageQueryOptions,
  type DeviceUpdate,
  type GroupedUpdate,
  type UpdateFilter,
  type UpdateSort,
} from "./queries";
import { statusesOf, statusSearch, type UpdateSearch } from "./search";
import { UpdateFields } from "./UpdateFields";
import { STATUS, STATUSES } from "./words";

const PAGE_SIZE = 50;
const COUNT = new Intl.NumberFormat();

const keyOf = (u: DeviceUpdate) => `${u.device_id} ${u.id}`;

const count = (key: "installed" | "pending" | "missing"): Column<GroupedUpdate> => ({
  key,
  header: STATUS[key],
  width: "7rem",
  render: (u) => u.devices[key],
});

/** The order says nothing here: those missing on the most devices are first. */
const GROUPED: Column<GroupedUpdate>[] = [
  ...[kbColumn, titleColumn, classificationColumn, severityColumn].map((c) => ({
    ...c,
    sortable: false,
  })),
  count("installed"),
  count("pending"),
  count("missing"),
];

/**
 * Updates on the devices the user may see, or on those of one company, by
 * filter. What is chosen is in the address.
 */
export function UpdateList({
  companyId,
  search,
  onSearch,
}: {
  companyId?: string;
  search: UpdateSearch;
  /** Changes what the address says; undefined takes a part out of it. */
  onSearch: (change: Partial<UpdateSearch>) => void;
}) {
  useDeviceEvents();
  const canInstall = useCan("patching.manage");
  const [text, setText] = useState(search.q ?? "");
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [installing, setInstalling] = useState<readonly DeviceUpdate[]>([]);
  const grouped = search.grouped === true;
  const page = search.page ?? 1;
  const statuses = statusesOf(search);
  const filter: UpdateFilter = {
    q: search.q,
    company_id: companyId ?? search.company,
    site_id: search.site,
    device_type: search.type,
    status: statuses.length === 0 ? undefined : statuses.join(","),
    classification: search.classification,
    severity: search.severity,
    offset: (page - 1) * PAGE_SIZE,
    limit: PAGE_SIZE,
  };
  const sort = search.sort ?? "since";
  const order = search.order ?? "desc";
  const byDevice = useQuery({
    ...updatePageQueryOptions({ ...filter, sort, order }),
    enabled: !grouped,
  });
  const byUpdate = useQuery({ ...groupedUpdatesQueryOptions(filter), enabled: grouped });
  const list = grouped ? byUpdate : byDevice;
  const rows = byDevice.data?.items ?? [];
  const chosen = grouped ? [] : rows.filter((u) => u.installable && selected.has(keyOf(u)));
  const matching = list.data?.matching ?? 0;
  const pages = Math.max(1, Math.ceil(matching / PAGE_SIZE));

  const change = (next: Partial<UpdateSearch>) => {
    setSelected(new Set());
    onSearch({ page: undefined, ...next });
  };
  const type = useDebouncedCallback((q: string) => {
    change({ q: q.trim() === "" ? undefined : q.trim() });
  }, 250);

  const columns: Column<DeviceUpdate>[] = [
    ...(canInstall
      ? [
          selectColumn<DeviceUpdate>({
            rows,
            rowKey: keyOf,
            name: (u) => `${u.title} on ${u.device_name}`,
            can: (u) => u.installable,
            selected,
            onChange: setSelected,
          }),
        ]
      : []),
    kbColumn,
    titleColumn,
    deviceColumn,
    ...(companyId === undefined ? [companyColumn] : []),
    siteColumn,
    statusColumn,
    classificationColumn,
    severityColumn,
    installedByColumn,
  ];

  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Group gap="lg">
          <Title
            order={companyId === undefined ? 1 : 2}
            size={companyId === undefined ? undefined : "h3"}
          >
            Updates
          </Title>
          <Text size="sm" c="dimmed" aria-live="polite">
            {COUNT.format(matching)} found
            {chosen.length === 0 ? "" : `, ${String(chosen.length)} selected`}
          </Text>
        </Group>
        {canInstall && (
          <Button
            leftSection={<IconDownload aria-hidden size="1rem" />}
            disabled={chosen.length === 0}
            onClick={() => {
              setInstalling(chosen);
            }}
          >
            Install
          </Button>
        )}
      </Group>
      <Group gap="sm" align="flex-end">
        <TextInput
          aria-label="Search updates"
          placeholder="Search by KB, title or device"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          w="22rem"
          value={text}
          onChange={(e) => {
            setText(e.currentTarget.value);
            type(e.currentTarget.value);
          }}
        />
        <Switch
          label="Group by update"
          pb="xs"
          checked={grouped}
          onChange={(e) => {
            change({ grouped: e.currentTarget.checked ? true : undefined });
          }}
        />
      </Group>
      <Group gap="sm" align="flex-end">
        <PlaceFields
          value={search}
          {...(companyId === undefined ? {} : { company: companyId })}
          onChange={change}
        />
        <MultiSelect
          label="Status"
          placeholder={statuses.length === 0 ? "All" : undefined}
          miw="13rem"
          maw="26rem"
          clearable
          data={STATUSES.map((s) => ({ value: s, label: STATUS[s] }))}
          value={statuses}
          onChange={(v) => {
            change({ status: statusSearch(v) });
          }}
        />
        <UpdateFields value={search} onChange={change} />
        <Select
          label="Device Type"
          placeholder="Any"
          w="9rem"
          clearable
          data={[
            { value: "desktop", label: "Desktop" },
            { value: "server", label: "Server" },
          ]}
          value={search.type ?? null}
          onChange={(v) => {
            change({ type: v ?? undefined });
          }}
        />
      </Group>
      {list.data === undefined ? (
        <Pending what="The updates" error={list.error} />
      ) : list.data.items.length === 0 ? (
        <Text size="sm" c="dimmed">
          No updates match.
        </Text>
      ) : grouped ? (
        <DataTable
          id="updates-grouped"
          label="Updates"
          columns={GROUPED}
          rows={byUpdate.data?.items ?? []}
          rowKey={(u) => u.id}
          sort={null}
          minWidth="68rem"
        />
      ) : (
        <DataTable
          id={companyId === undefined ? "updates" : "company-updates"}
          label="Updates"
          columns={columns}
          rows={rows}
          rowKey={keyOf}
          sort={{ key: sort, direction: order }}
          onSortChange={(next) => {
            change({ sort: next.key as UpdateSort, order: next.direction });
          }}
          minWidth="100rem"
        />
      )}
      {(pages > 1 || page > 1) && (
        <Group justify="center">
          <Pagination
            total={pages}
            value={page}
            onChange={(p) => {
              change({ page: p === 1 ? undefined : p });
            }}
          />
        </Group>
      )}
      <InstallModal
        updates={installing}
        onClose={() => {
          setInstalling([]);
        }}
        onDone={() => {
          setInstalling([]);
          setSelected(new Set());
        }}
      />
    </Stack>
  );
}
