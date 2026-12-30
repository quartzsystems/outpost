// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Checkbox, Group } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { Schemas } from "../api/client";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { tableColumns, type DeviceColumn, type RowData } from "./columns";
import type { DeviceExtra, DeviceView } from "./queries";
import { Connected, StatusDot } from "./StatusDot";
import { UninstallBadge } from "./Uninstall";

type ViewDensity = Schemas["ViewDensity"];

const DENSITY = { compact: 2, normal: "xs", comfortable: "md" } as const;

interface Props {
  /** Names the table for remembering its column widths. */
  id: string;
  /** Beside the select box, the status and the name, which are always first. */
  columns: readonly DeviceColumn[];
  density: ViewDensity;
  devices: readonly DeviceView[];
  extras: readonly DeviceExtra[];
  sort: SortState;
  onSortChange: (sort: SortState) => void;
  selected: ReadonlySet<string>;
  onSelectedChange: (selected: Set<string>) => void;
}

/** A page of devices. */
export function DevicesTable({
  id,
  columns,
  density,
  devices,
  extras,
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

  const first: Column<RowData>[] = [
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
      render: ({ device: d }) => (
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
      render: ({ device: d }) => (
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
      render: ({ device: d }) => (
        <Group gap="xs" wrap="nowrap">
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
          <UninstallBadge uninstall={d.uninstall} />
        </Group>
      ),
    },
  ];

  const known = new Map(extras.map((e) => [e.device_id, e]));
  const versionApart = columns.includes("os_version");
  return (
    <DataTable
      // Widths are kept for each view; other columns start anew.
      key={`${id} ${columns.join(" ")}`}
      id={id}
      label="Devices"
      columns={[...first, ...tableColumns(columns)]}
      rows={devices.map((device) => ({ device, extra: known.get(device.id), versionApart }))}
      rowKey={(r) => r.device.id}
      sort={sort}
      onSortChange={onSortChange}
      spacing={DENSITY[density]}
      minWidth={`${String(16 + columns.length * 9)}rem`}
    />
  );
}
