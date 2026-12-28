// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Checkbox, Group, Text } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import { AlertCount } from "../alerts/Severity";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { FriendlyName } from "./FriendlyName";
import { OsIcon } from "./OsIcon";
import type { DeviceView } from "./queries";
import { RemoteMenu } from "./RemoteMenu";
import { StatusDot } from "./StatusDot";
import { dateTime, deviceType, osText } from "./words";

function None() {
  return (
    <Text span size="sm" c="dimmed">
      —
    </Text>
  );
}

interface Props {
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

  const columns: Column<DeviceView>[] = [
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
      width: "2.5rem",
      resizable: false,
      render: (d) => <StatusDot agent={d.agents.rmm} alerts={d.alerts.open} />,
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
    { key: "remote", header: "Remote", render: (d) => <RemoteMenu name={d.name} /> },
    { key: "device_type", header: "Device Type", sortable: true, render: deviceType },
    ...(showCompany ? [company] : []),
    { key: "site", header: "Site", sortable: true, render: (d) => d.site.name },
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
    {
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
    },
    {
      key: "alerts",
      header: "Alerts",
      width: "5.5rem",
      render: (d) => <AlertCount alerts={d.alerts} />,
    },
  ];

  return (
    <DataTable
      // The two tables have different columns, so widths of their own.
      id={showCompany ? "devices" : "company-devices"}
      label="Devices"
      columns={columns}
      rows={devices}
      rowKey={(d) => d.id}
      sort={sort}
      onSortChange={onSortChange}
      minWidth="90rem"
    />
  );
}
