// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Loader, Stack, Text, TextInput, Title } from "@mantine/core";
import { IconAlertCircle, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { DataTable, type Column } from "../components/DataTable";
import { Facts } from "./Facts";
import {
  hardwareQueryOptions,
  softwareQueryOptions,
  type Hardware,
  type Software,
} from "./metrics";
import { bytes } from "./units";
import { dateTime } from "./words";

function Loading({ what }: { what: string }) {
  return (
    <Center py="xl">
      <Loader size="sm" aria-label={`Loading ${what}`} />
    </Center>
  );
}

function Failed({ what, error }: { what: string; error: Error }) {
  return (
    <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
      The {what} could not be loaded. {error.message}
    </Alert>
  );
}

const NOT_YET = "The device has not reported this yet.";

function Section<T>({
  id,
  title,
  rows,
  columns,
  rowKey,
}: {
  id: string;
  title: string;
  rows: readonly T[];
  columns: Column<T>[];
  rowKey: (row: T) => string;
}) {
  return (
    <Stack gap="xs">
      <Title order={2} size="h4">
        {title}
      </Title>
      {rows.length === 0 ? (
        <Text size="sm" c="dimmed">
          None reported.
        </Text>
      ) : (
        <DataTable id={id} label={title} columns={columns} rows={rows} rowKey={rowKey} />
      )}
    </Stack>
  );
}

const or = (text: string): ReactNode => (text === "" ? "—" : text);
const DISK_KIND = { ssd: "SSD", hard_disk: "Hard disk" } as const;

function cores(h: Hardware): string | null {
  if (h.cpu_cores === 0) return null;
  const threads = h.cpu_threads > h.cpu_cores ? `, ${String(h.cpu_threads)} threads` : "";
  return `${String(h.cpu_cores)}${threads}`;
}

/** A device's inventory: system, disks, volumes and network adapters. */
export function InventoryTab({ device }: { device: string }) {
  const { data, error } = useQuery(hardwareQueryOptions(device));
  if (error !== null) return <Failed what="inventory" error={error} />;
  if (data === undefined) return <Loading what="inventory" />;
  const h = data.hardware;
  if (h === null) {
    return (
      <Text size="sm" c="dimmed">
        {NOT_YET}
      </Text>
    );
  }
  return (
    <Stack gap="lg" maw="70rem">
      <Facts
        title="System"
        rows={[
          ["Manufacturer", or(h.manufacturer)],
          ["Model", or(h.model)],
          ["Serial number", or(h.serial_number)],
          ["Firmware", or(h.firmware_version)],
          ["CPU", or(h.cpu_model)],
          ["Cores", cores(h)],
          ["Memory", h.memory_bytes === 0 ? null : bytes(h.memory_bytes)],
          ["Reported", dateTime(h.reported_at)],
        ]}
      />
      <Section
        id="inventory-disks"
        title="Disks"
        rows={h.disks.map((d, i) => ({ ...d, key: String(i) }))}
        rowKey={(d) => d.key}
        columns={[
          { key: "model", header: "Model", render: (d) => or(d.model) },
          { key: "size", header: "Size", render: (d) => bytes(d.size_bytes) },
          {
            key: "kind",
            header: "Kind",
            render: (d) => (d.kind === null ? "—" : DISK_KIND[d.kind]),
          },
        ]}
      />
      <Section
        id="inventory-volumes"
        title="Volumes"
        rows={h.volumes}
        rowKey={(v) => v.name}
        columns={[
          { key: "name", header: "Name", render: (v) => v.name },
          {
            key: "file_system",
            header: "File System",
            render: (v) => or(v.file_system),
          },
          { key: "size", header: "Size", render: (v) => bytes(v.size_bytes) },
        ]}
      />
      <Section
        id="inventory-adapters"
        title="Network Adapters"
        rows={h.adapters.map((a, i) => ({ ...a, key: String(i) }))}
        rowKey={(a) => a.key}
        columns={[
          { key: "name", header: "Name", render: (a) => a.name },
          {
            key: "hardware_address",
            header: "Hardware Address",
            render: (a) => or(a.hardware_address),
          },
          {
            key: "ip",
            header: "IP Addresses",
            render: (a) => or(a.ip_addresses.join(", ")),
          },
        ]}
      />
    </Stack>
  );
}

/** "2026-03-04" as a date in the user's format. */
function day(iso: string | null): string {
  if (iso === null) return "—";
  // Noon, so that no time zone makes it another day.
  return new Date(`${iso}T12:00:00`).toLocaleDateString(undefined, {
    dateStyle: "medium",
  });
}

const SOFTWARE: Column<Software & { key: string }>[] = [
  {
    key: "name",
    header: "Name",
    sortValue: (s) => s.name,
    render: (s) => s.name,
  },
  {
    key: "version",
    header: "Version",
    sortValue: (s) => s.version,
    render: (s) => or(s.version),
  },
  {
    key: "publisher",
    header: "Publisher",
    sortValue: (s) => s.publisher,
    render: (s) => or(s.publisher),
  },
  {
    key: "installed_on",
    header: "Installed",
    width: "10rem",
    sortValue: (s) => s.installed_on ?? "",
    render: (s) => day(s.installed_on),
  },
];

/** The programs installed on a device. */
export function SoftwareTab({ device }: { device: string }) {
  const { data, error } = useQuery(softwareQueryOptions(device));
  const [search, setSearch] = useState("");
  if (error !== null) return <Failed what="software" error={error} />;
  if (data === undefined) return <Loading what="software" />;
  if (data.reported_at === null) {
    return (
      <Text size="sm" c="dimmed">
        {NOT_YET}
      </Text>
    );
  }
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const rows = data.items
    .map((s, i) => ({ ...s, key: String(i) }))
    .filter((s) => {
      const text = `${s.name} ${s.version} ${s.publisher}`.toLowerCase();
      return words.every((w) => text.includes(w));
    });
  return (
    <Stack gap="md">
      <TextInput
        aria-label="Search software"
        placeholder="Search by name, version or publisher"
        leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
        value={search}
        onChange={(e) => {
          setSearch(e.currentTarget.value);
        }}
        maw="30rem"
      />
      <Text size="sm" c="dimmed" aria-live="polite">
        {rows.length === data.items.length
          ? `${String(rows.length)} installed`
          : `${String(rows.length)} of ${String(data.items.length)} match`}
        , reported {dateTime(data.reported_at)}
      </Text>
      {rows.length > 0 && (
        <DataTable
          id="software"
          label="Software"
          columns={SOFTWARE}
          rows={rows}
          rowKey={(s) => s.key}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
    </Stack>
  );
}
