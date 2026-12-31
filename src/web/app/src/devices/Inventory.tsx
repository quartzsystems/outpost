// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Center,
  Loader,
  SimpleGrid,
  Stack,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { IconAlertCircle, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { DataTable, type Column } from "../components/DataTable";
import type { Schemas } from "../api/client";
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

/** Null: the device has not told. */
type Rows<T> = readonly T[] | null;

function Section<T>({
  id,
  title,
  rows,
  missing = "",
  columns,
}: {
  id: string;
  title: string;
  rows: Rows<T>;
  /** Why there are no rows, where they are null. */
  missing?: string;
  columns: Column<T & { key: string }>[];
}) {
  return (
    <Stack gap="xs" component="section" aria-label={title} miw={0}>
      <Title order={2} size="h4">
        {title}
      </Title>
      {rows === null || rows.length === 0 ? (
        <Text size="sm" c="dimmed">
          {rows === null ? missing : "None"}
        </Text>
      ) : (
        <DataTable
          id={id}
          label={title}
          columns={columns}
          rows={rows.map((r, i) => ({ ...r, key: String(i) }))}
          rowKey={(r) => r.key}
          minWidth="30rem"
        />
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

const PERIPHERAL: Record<Schemas["PeripheralKindView"], string> = {
  monitor: "Monitor",
  printer: "Printer",
  keyboard: "Keyboard",
  mouse: "Mouse",
  camera: "Camera",
  audio: "Audio",
  usb: "USB device",
};
const ACCOUNT: Record<Schemas["AccountKindView"], string> = {
  administrator: "Administrator",
  standard: "Standard",
  guest: "Guest",
};
const SHARE: Record<Schemas["ShareKindView"], string> = {
  folder: "Folder",
  printer: "Printer",
  device: "Device",
  ipc: "Named pipes",
};

/** "Yes" and "No"; a dash for what the system does not tell. */
const yes = (is: boolean | null, words: readonly [string, string] = ["Yes", "No"]) =>
  is === null ? "—" : is ? words[0] : words[1];

/** "Present: enabled, activated, not owned". */
function tpmStatus(tpm: Schemas["TpmView"]): string {
  if (!tpm.present) return "Not present";
  const states = [
    [tpm.enabled, "enabled"],
    [tpm.activated, "activated"],
    [tpm.owned, "owned"],
  ] as const;
  const known = states
    .filter(([is]) => is !== null)
    .map(([is, word]) => (is === true ? word : `not ${word}`));
  return known.length === 0 ? "Present" : `Present: ${known.join(", ")}`;
}

function Tpm({ tpm, missing }: { tpm: Schemas["TpmView"] | null; missing: string }) {
  if (tpm === null) {
    return <Section id="inventory-tpm" title="TPM Details" rows={null} missing={missing} columns={[]} />;
  }
  return (
    <Facts
      title="TPM Details"
      rows={[
        ["Status", tpmStatus(tpm)],
        ...(tpm.present
          ? ([
              ["Manufacturer Name", or(tpm.manufacturer)],
              ["Manufacturer Version", or(tpm.manufacturer_version)],
              ["Specification Version", or(tpm.specification)],
            ] satisfies [string, ReactNode][])
          : []),
      ]}
    />
  );
}

const lines = (texts: readonly string[]): ReactNode =>
  texts.length === 0 ? "—" : texts.map((t) => <div key={t}>{t}</div>);

/** A device's inventory: what it is made of and what is attached, and what is on its network. */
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
  const missing = (section: Schemas["InventorySection"]) =>
    h.not_available.includes(section) ? "Not available on this system" : "Needs a newer agent";
  return (
    <SimpleGrid cols={{ base: 1, lg: 2 }} spacing="lg">
      <Stack gap="lg" miw={0}>
        <Facts
          title="System"
          rows={[
            ["Manufacturer", or(h.manufacturer)],
            ["Model", or(h.model)],
            ["Serial number", or(h.serial_number)],
            ["Firmware", or(h.firmware_version)],
            ["System UUID", or(h.system_uuid)],
            ["CPU", or(h.cpu_model)],
            ["Cores", cores(h)],
            ["Memory", h.memory_bytes === 0 ? null : bytes(h.memory_bytes)],
            ["Reported", dateTime(h.reported_at)],
          ]}
        />
        <Tpm tpm={h.tpm} missing={missing("tpm")} />
        <Section
          id="inventory-graphics"
          title="Graphics Cards"
          rows={h.graphics_cards}
          missing={missing("graphics_cards")}
          columns={[
            { key: "name", header: "Name", render: (g) => or(g.name) },
            {
              key: "resolution",
              header: "Resolution",
              render: (g) => (g.width === 0 ? "—" : `${String(g.width)} × ${String(g.height)}`),
            },
            {
              key: "processor",
              header: "Video Processor",
              render: (g) => or(g.video_processor),
            },
            { key: "availability", header: "Availability", render: (g) => or(g.availability) },
          ]}
        />
        <Section
          id="inventory-disks"
          title="Disks"
          rows={h.disks}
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
          id="inventory-peripherals"
          title="Peripherals"
          rows={h.peripherals}
          missing={missing("peripherals")}
          columns={[
            { key: "kind", header: "Type", render: (p) => PERIPHERAL[p.kind] },
            { key: "name", header: "Name", render: (p) => p.name },
            { key: "description", header: "Description", render: (p) => or(p.description) },
          ]}
        />
      </Stack>
      <Stack gap="lg" miw={0}>
        <Stack gap="lg" component="section" aria-label="Network">
          {h.adapters.length === 0 ? (
            <Section id="inventory-network" title="Network" rows={[]} columns={[]} />
          ) : (
            // Nine things of each are too many for half a page's columns.
            h.adapters.map((a, i) => (
              <Facts
                key={String(i)}
                title={h.adapters.length === 1 ? "Network" : `Network: ${a.name}`}
                rows={[
                  ["Adapter", or(a.name)],
                  ["IP Address", lines(a.ip_addresses)],
                  ["Subnet", lines([...new Set(a.subnets)])],
                  ["MAC Address", or(a.hardware_address)],
                  ["Gateway", lines(a.gateways)],
                  ["DHCP Enabled", yes(a.dhcp_enabled)],
                  ["DHCP Server", or(a.dhcp_server)],
                  ["Lease Obtained", dateTime(a.lease_obtained)],
                  ["Lease Expires", dateTime(a.lease_expires)],
                ]}
              />
            ))
          )}
        </Stack>
        <Section
          id="inventory-accounts"
          title="User Accounts"
          rows={h.user_accounts}
          missing={missing("user_accounts")}
          columns={[
            { key: "name", header: "Username", render: (a) => a.name },
            { key: "kind", header: "Type", render: (a) => ACCOUNT[a.kind] },
            {
              key: "status",
              header: "Status",
              render: (a) => yes(a.enabled, ["Enabled", "Disabled"]),
            },
            {
              key: "locked",
              header: "Account Lockout",
              render: (a) => yes(a.locked, ["Locked", "Not locked"]),
            },
          ]}
        />
        <Section
          id="inventory-shares"
          title="Shares"
          rows={h.shares}
          missing={missing("shares")}
          columns={[
            { key: "name", header: "Name", render: (s) => s.name },
            { key: "caption", header: "Caption", render: (s) => or(s.caption) },
            {
              key: "kind",
              header: "Type",
              render: (s) => `${SHARE[s.kind]}${s.administrative ? " (administrative)" : ""}`,
            },
            { key: "access", header: "User Access", render: (s) => lines(s.access === "" ? [] : s.access.split("; ")) },
            { key: "path", header: "Path", render: (s) => or(s.path) },
          ]}
        />
      </Stack>
    </SimpleGrid>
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
