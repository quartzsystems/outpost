// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Badge, Checkbox, Group, Text } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import { AlertCount } from "../alerts/Severity";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { PolicyLink } from "../policies/PolicyLink";
import { FriendlyName } from "./FriendlyName";
import { OsIcon } from "./OsIcon";
import type { DeviceView } from "./queries";
import { RemoteMenu } from "./RemoteMenu";
import { Connected, StatusDot } from "./StatusDot";
import { dateTime, deviceType, osText } from "./words";

function None() {
  return (
    <Text span size="sm" c="dimmed">
      —
    </Text>
  );
}

/** Which columns are shown. */
export type DeviceColumns = "general" | "patching";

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

interface Props {
  show?: DeviceColumns;
  devices: readonly DeviceView[];
  /** Whether to name each device's company. */
  showCompany: boolean;
  sort: SortState;
  onSortChange: (sort: SortState) => void;
  selected: ReadonlySet<string>;
  onSelectedChange: (selected: Set<string>) => void;
}

/** A page of devices. */
export function DevicesTable({
  show = "general",
  devices,
  showCompany,
  sort,
  onSortChange,
  selected,
  onSelectedChange,
}: Props) {
  const all = devices.length > 0 && devices.every((d) => selected.has(d.id));
  const some = devices.some((d) => selected.has(d.id));
  const toggle = (id: string) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelectedChange(next);
  };

  const company: Column<DeviceView> = {
    key: "company",
    header: "Company",
    sortable: true,
    render: (d) => (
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
  };

  const os: Column<DeviceView> = {
    key: "os",
    header: "OS",
    sortable: true,
    render: (d) => (
      <Group gap="xs" wrap="nowrap">
        <OsIcon family={d.os_family} />
        <Text size="sm" truncate>
          {osText(d)}
        </Text>
      </Group>
    ),
  };
  const site: Column<DeviceView> = {
    key: "site",
    header: "Site",
    sortable: true,
    render: (d) => d.site.name,
  };

  const first: Column<DeviceView>[] = [
    {
      key: "select",
      header: "Select",
      width: "3rem",
      resizable: false,
      headerContent: (
        <Checkbox
          aria-label="Select all shown"
          checked={all}
          indeterminate={some && !all}
          onChange={() => {
            onSelectedChange(all ? new Set() : new Set(devices.map((d) => d.id)));
          }}
        />
      ),
      render: (d) => (
        <Checkbox
          aria-label={`Select ${d.name}`}
          checked={selected.has(d.id)}
          onChange={() => {
            toggle(d.id);
          }}
        />
      ),
    },
    {
      key: "status",
      header: "Status",
      headerContent: "",
      width: "3.5rem",
      resizable: false,
      render: (d) => (
        <Group gap="0.25rem" wrap="nowrap">
          <StatusDot agent={d.agents.rmm} alerts={d.alerts.open} />
          <Connected user={d.remote_user} />
        </Group>
      ),
    },
    {
      key: "name",
      header: "Name",
      sortable: true,
      render: (d) => (
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          display="block"
          renderRoot={(props) => (
            <Link to="/devices/$shortId" params={{ shortId: String(d.short_id) }} {...props} />
          )}
        >
          {d.name}
        </Anchor>
      ),
    },
    {
      key: "friendly_name",
      header: "Friendly Name",
      sortable: true,
      render: (d) => <FriendlyName device={d} />,
    },
  ];
  const general: Column<DeviceView>[] = [
    { key: "remote", header: "Remote", render: (d) => <RemoteMenu device={d} /> },
    { key: "device_type", header: "Device Type", sortable: true, render: deviceType },
    ...(showCompany ? [company] : []),
    site,
    {
      key: "last_user",
      header: "Last User",
      sortable: true,
      render: (d) => d.last_user ?? <None />,
    },
    {
      key: "last_restart",
      header: "Last Restart",
      sortable: true,
      render: (d) => dateTime(d.last_restart) ?? <None />,
    },
    os,
    {
      key: "alerts",
      header: "Alerts",
      width: "5.5rem",
      render: (d) => <AlertCount alerts={d.alerts} />,
    },
  ];
  // Zeros of a device whose updates nobody looks after say nothing.
  const counted = (d: DeviceView, n: number) => (d.patching.assessed_at === null ? <None /> : n);
  const patching: Column<DeviceView>[] = [
    ...(showCompany ? [company] : []),
    site,
    os,
    {
      key: "compliance",
      header: "Compliance",
      width: "8rem",
      sortable: true,
      render: (d) => <Compliance device={d} />,
    },
    {
      key: "pending",
      header: "Pending",
      width: "7rem",
      sortable: true,
      render: (d) => counted(d, d.patching.pending),
    },
    {
      key: "missing",
      header: "Missing",
      width: "7rem",
      sortable: true,
      render: (d) => counted(d, d.patching.missing),
    },
    {
      key: "restart_pending",
      header: "Restart Pending",
      sortable: true,
      render: (d) =>
        d.patching.restart_pending_since === null ? (
          <None />
        ) : (
          `Since ${dateTime(d.patching.restart_pending_since) ?? ""}`
        ),
    },
    {
      key: "last_assessed",
      header: "Last Assessed",
      sortable: true,
      render: (d) => dateTime(d.patching.assessed_at) ?? <None />,
    },
    {
      key: "update_policy",
      header: "Update Policy",
      sortable: true,
      render: (d) =>
        d.policy.updates === null ? <None /> : <PolicyLink policy={d.policy.updates} />,
    },
  ];

  return (
    <DataTable
      // These tables have different columns, so widths of their own.
      id={`${showCompany ? "devices" : "company-devices"}${show === "patching" ? "-patching" : ""}`}
      label="Devices"
      columns={[...first, ...(show === "patching" ? patching : general)]}
      rows={devices}
      rowKey={(d) => d.id}
      sort={sort}
      onSortChange={onSortChange}
      minWidth={show === "patching" ? "100rem" : "90rem"}
    />
  );
}
