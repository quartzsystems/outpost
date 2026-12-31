// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Every column a table of devices can have: what it is called, how it shows,
// and what a condition can ask of it.

import { Anchor, Badge, Group, Text } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { AlertCount } from "../alerts/Severity";
import type { Schemas } from "../api/client";
import type { Column } from "../components/DataTable";
import { DateText } from "../components/DateText";
import { PackageLink } from "../packages/PackagePicker";
import { PolicyLink } from "../policies/PolicyLink";
import { FriendlyName } from "./FriendlyName";
import { HypervisorLink } from "./HypervisorLink";
import { OsIcon } from "./OsIcon";
import type { DeviceExtra, DeviceView } from "./queries";
import { RemoteMenu } from "./RemoteMenu";
import { bytes } from "./units";
import { dateTime, deviceType, osText } from "./words";

export type DeviceColumn = Schemas["DeviceColumn"];

/** What a cell is made of. */
export interface RowData {
  device: DeviceView;
  /** Undefined until it is loaded. */
  extra: DeviceExtra | undefined;
  /** Whether the version of the system has a column of its own. */
  versionApart: boolean;
}

export type ColumnKind =
  | { of: "text" }
  | { of: "number"; unit?: string }
  | { of: "date" }
  | { of: "choice"; choices: { value: string; label: string }[] }
  | { of: "yes_no" };

interface ColumnInfo {
  /** In the list of columns; also the header, unless that is given. */
  label: string;
  header?: string;
  category: string;
  kind: ColumnKind;
  width?: string;
  /** Needs what only `extras` has. */
  extra?: true;
  /** Always there: for conditions and sorting only. */
  fixed?: true;
  render: (row: RowData) => ReactNode;
}

function None() {
  return (
    <Text span size="sm" c="dimmed">
      —
    </Text>
  );
}

const or = (text: string | null | undefined): ReactNode =>
  text === null || text === undefined || text === "" ? <None /> : text;
const amount = (n: number | null | undefined): ReactNode =>
  n === null || n === undefined || n === 0 ? <None /> : bytes(n);

/** As the worst of the updates that count. */
function Compliance({ device: { patching: p } }: { device: DeviceView }) {
  if (p.compliance === null) return <None />;
  const color = p.missing > 0 ? "red" : p.pending > 0 ? "yellow" : "green";
  return (
    <Badge variant="light" color={color}>
      {p.compliance}%
    </Badge>
  );
}

// Zeros of a device whose updates nobody looks after say nothing.
const counted = (d: DeviceView, n: number) => (d.patching.assessed_at === null ? <None /> : n);

const TEXT: ColumnKind = { of: "text" };
const DATE: ColumnKind = { of: "date" };
const NUMBER: ColumnKind = { of: "number" };
const GB: ColumnKind = { of: "number", unit: "GB" };

export const COLUMNS: Record<DeviceColumn, ColumnInfo> = {
  status: {
    label: "Status",
    category: "Device",
    kind: {
      of: "choice",
      choices: [
        { value: "online", label: "Online" },
        { value: "offline", label: "Offline" },
      ],
    },
    fixed: true,
    render: () => null,
  },
  name: { label: "Name", category: "Device", kind: TEXT, fixed: true, render: () => null },
  friendly_name: {
    label: "Friendly Name",
    category: "Device",
    kind: TEXT,
    render: ({ device }) => <FriendlyName device={device} />,
  },
  remote: {
    label: "Remote",
    category: "Device",
    kind: {
      of: "choice",
      choices: [
        { value: "in_session", label: "In a session" },
        { value: "online", label: "Remote agent online" },
        { value: "offline", label: "Remote agent offline" },
      ],
    },
    render: ({ device }) => <RemoteMenu device={device} />,
  },
  device_type: {
    label: "Device Type",
    category: "Device",
    kind: {
      of: "choice",
      choices: [
        { value: "desktop", label: "Desktop" },
        { value: "server", label: "Server" },
        { value: "hypervisor", label: "Hypervisor" },
        { value: "virtual_desktop", label: "Desktop (Virtual)" },
        { value: "virtual_server", label: "Server (Virtual)" },
        { value: "virtual_hypervisor", label: "Hypervisor (Virtual)" },
      ],
    },
    render: ({ device }) => deviceType(device),
  },
  hypervisor: {
    label: "Hypervisor",
    category: "Device",
    kind: TEXT,
    extra: true,
    render: ({ extra }) =>
      extra?.hypervisor == null ? <None /> : <HypervisorLink of={extra.hypervisor} />,
  },
  os: {
    label: "Operating System",
    header: "OS",
    category: "Device",
    kind: TEXT,
    render: ({ device: d, versionApart }) => (
      <Group gap="xs" wrap="nowrap">
        <OsIcon family={d.os_family} />
        <Text size="sm" truncate>
          {versionApart ? d.os_name : osText(d)}
        </Text>
      </Group>
    ),
  },
  os_version: {
    label: "OS Version",
    category: "Device",
    kind: TEXT,
    render: ({ device }) => or(device.os_version),
  },
  last_user: {
    label: "Last User",
    category: "Device",
    kind: TEXT,
    render: ({ device }) => or(device.last_user),
  },
  last_restart: {
    label: "Last Restart",
    category: "Device",
    kind: DATE,
    render: ({ device }) => or(dateTime(device.last_restart)),
  },
  last_seen: {
    label: "Last Seen",
    category: "Device",
    kind: DATE,
    render: ({ device }) => or(dateTime(device.agents.rmm.last_seen_at)),
  },
  agent_version: {
    label: "Agent Version",
    category: "Device",
    kind: TEXT,
    render: ({ device }) => or(device.agents.rmm.version),
  },
  enrolled_on: {
    label: "Enrolled On",
    category: "Device",
    kind: DATE,
    render: ({ device }) => <DateText iso={device.created_at} />,
  },
  company: {
    label: "Company",
    category: "Client",
    kind: TEXT,
    render: ({ device: d }) => (
      <Anchor
        size="sm"
        truncate
        display="block"
        renderRoot={(props) => (
          <Link
            to="/companies/$shortId"
            params={{ shortId: String(d.company.short_id) }}
            {...props}
          />
        )}
      >
        {d.company.name}
      </Anchor>
    ),
  },
  site: { label: "Site", category: "Client", kind: TEXT, render: ({ device }) => device.site.name },
  groups: {
    label: "Groups",
    category: "Client",
    kind: TEXT,
    extra: true,
    render: ({ extra }) =>
      extra === undefined || extra.groups.length === 0 ? (
        <None />
      ) : (
        <Group gap="xs">
          {extra.groups.map((g) => (
            <Anchor
              key={g.short_id}
              size="sm"
              renderRoot={(props) => (
                <Link to="/groups/$shortId" params={{ shortId: String(g.short_id) }} {...props} />
              )}
            >
              {g.name}
            </Anchor>
          ))}
        </Group>
      ),
  },
  manufacturer: {
    label: "Manufacturer",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.manufacturer),
  },
  model: {
    label: "Model",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.model),
  },
  serial_number: {
    label: "Serial Number",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.serial_number),
  },
  processor: {
    label: "Processor",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.processor),
  },
  memory: {
    label: "Memory",
    category: "Hardware",
    kind: GB,
    extra: true,
    width: "8rem",
    render: ({ extra }) => amount(extra?.memory_bytes),
  },
  storage: {
    label: "Storage",
    category: "Hardware",
    kind: GB,
    extra: true,
    width: "8rem",
    render: ({ extra }) => amount(extra?.storage_bytes),
  },
  free_storage: {
    label: "Free Storage",
    category: "Hardware",
    kind: GB,
    extra: true,
    width: "8rem",
    render: ({ extra }) =>
      extra?.free_bytes === null || extra === undefined ? <None /> : bytes(extra.free_bytes),
  },
  ip_addresses: {
    label: "IP Addresses",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.ip_addresses.join(", ")),
  },
  mac_addresses: {
    label: "MAC Addresses",
    category: "Hardware",
    kind: TEXT,
    extra: true,
    render: ({ extra }) => or(extra?.mac_addresses.join(", ")),
  },
  alerts: {
    label: "Open Alerts",
    header: "Alerts",
    category: "Monitoring",
    kind: NUMBER,
    width: "6.5rem",
    render: ({ device }) => <AlertCount alerts={device.alerts} />,
  },
  compliance: {
    label: "Compliance",
    category: "Patching",
    kind: { of: "number", unit: "%" },
    width: "8rem",
    render: ({ device }) => <Compliance device={device} />,
  },
  pending: {
    label: "Pending",
    category: "Patching",
    kind: NUMBER,
    width: "7rem",
    render: ({ device: d }) => counted(d, d.patching.pending),
  },
  missing: {
    label: "Missing",
    category: "Patching",
    kind: NUMBER,
    width: "7rem",
    render: ({ device: d }) => counted(d, d.patching.missing),
  },
  restart_pending: {
    label: "Restart Pending",
    category: "Patching",
    kind: { of: "yes_no" },
    render: ({ device: { patching: p } }) =>
      p.restart_pending_since === null ? (
        <None />
      ) : (
        `Since ${dateTime(p.restart_pending_since) ?? ""}`
      ),
  },
  last_assessed: {
    label: "Last Assessed",
    category: "Patching",
    kind: DATE,
    render: ({ device }) => or(dateTime(device.patching.assessed_at)),
  },
  package: {
    label: "Package",
    category: "Policy",
    kind: TEXT,
    render: ({ device }) => <PackageLink of={device.policy.package} />,
  },
  endpoint_policy: {
    label: "Endpoint Policy",
    category: "Policy",
    kind: TEXT,
    render: ({ device }) => <PolicyLink policy={device.policy} />,
  },
  update_policy: {
    label: "Update Policy",
    category: "Policy",
    kind: TEXT,
    render: ({ device }) =>
      device.policy.updates === null ? <None /> : <PolicyLink policy={device.policy.updates} />,
  },
};

const ALL = Object.keys(COLUMNS) as DeviceColumn[];

/** For a select: the columns under their categories. */
export function columnOptions(
  which: (column: DeviceColumn) => boolean,
): { group: string; items: { value: DeviceColumn; label: string }[] }[] {
  const groups = new Map<string, { value: DeviceColumn; label: string }[]>();
  for (const c of ALL.filter(which)) {
    const { category, label } = COLUMNS[c];
    groups.set(category, [...(groups.get(category) ?? []), { value: c, label }]);
  }
  return [...groups].map(([group, items]) => ({ group, items }));
}

export const needsExtras = (columns: readonly DeviceColumn[]) =>
  columns.some((c) => COLUMNS[c].extra === true);

/** These columns as a table takes them. */
export function tableColumns(columns: readonly DeviceColumn[]): Column<RowData>[] {
  return columns.map((key) => {
    const { label, header, width, render } = COLUMNS[key];
    return { key, header: header ?? label, sortable: true, width, render };
  });
}
