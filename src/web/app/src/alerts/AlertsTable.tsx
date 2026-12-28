// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Checkbox, Text } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { dateTime } from "../devices/words";
import type { AlertStatus, AlertView } from "./queries";
import { SeverityDot } from "./Severity";

function None() {
  return (
    <Text span size="sm" c="dimmed">
      —
    </Text>
  );
}

/** Why an alert closed, and by whom. */
function closedBecause(a: AlertView): string {
  switch (a.close_reason) {
    case "by_hand":
      return a.closed_by === null ? "By hand" : `By ${a.closed_by}`;
    case "check_removed":
      return "Check removed";
    case "device_archived":
      return "Device archived";
    default:
      return "Passed again";
  }
}

interface Props {
  alerts: readonly AlertView[];
  status: AlertStatus;
  showCompany: boolean;
  showDevice: boolean;
  sort: SortState;
  onSortChange: (sort: SortState) => void;
  selected: ReadonlySet<string>;
  onSelectedChange: (selected: Set<string>) => void;
}

/** A page of alerts. */
export function AlertsTable({
  alerts,
  status,
  showCompany,
  showDevice,
  sort,
  onSortChange,
  selected,
  onSelectedChange,
}: Props) {
  const all = alerts.length > 0 && alerts.every((a) => selected.has(a.id));
  const some = alerts.some((a) => selected.has(a.id));

  const device: Column<AlertView> = {
    key: "device",
    header: "Device",
    sortable: true,
    render: (a) => (
      <Anchor
        size="sm"
        truncate
        display="block"
        renderRoot={(props) => (
          <Link to="/devices/$shortId" params={{ shortId: String(a.device.short_id) }} {...props} />
        )}
      >
        {a.device.name}
      </Anchor>
    ),
  };
  const company: Column<AlertView> = {
    key: "company",
    header: "Company",
    sortable: true,
    render: (a) => (
      <Anchor
        size="sm"
        truncate
        display="block"
        renderRoot={(props) => (
          <Link
            to="/companies/$shortId"
            params={{ shortId: String(a.company.short_id) }}
            {...props}
          />
        )}
      >
        {a.company.name}
      </Anchor>
    ),
  };
  const site: Column<AlertView> = {
    key: "site",
    header: "Site",
    sortable: true,
    render: (a) => a.site.name,
  };

  const columns: Column<AlertView>[] = [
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
            onSelectedChange(all ? new Set() : new Set(alerts.map((a) => a.id)));
          }}
        />
      ),
      render: (a) => (
        <Checkbox
          aria-label={`Select ${a.check}, ${a.device.name}`}
          checked={selected.has(a.id)}
          onChange={() => {
            const next = new Set(selected);
            if (!next.delete(a.id)) next.add(a.id);
            onSelectedChange(next);
          }}
        />
      ),
    },
    {
      key: "severity",
      header: "Severity",
      headerLabel: <span />,
      width: "3.5rem",
      resizable: false,
      sortable: true,
      render: (a) => <SeverityDot severity={a.severity} />,
    },
    {
      key: "check",
      header: "Alert",
      sortable: true,
      render: (a) => (
        <Text size="sm" fw={500} truncate>
          {a.check}
        </Text>
      ),
    },
    {
      key: "message",
      header: "Message",
      sortable: true,
      render: (a) => (
        <Text size="sm" truncate title={a.message}>
          {a.message}
        </Text>
      ),
    },
    ...(showDevice ? [device] : []),
    ...(showCompany ? [company] : []),
    ...(showDevice ? [site] : []),
    {
      key: "opened",
      header: "Opened",
      sortable: true,
      render: (a) => dateTime(a.opened_at),
    },
    {
      key: "acknowledged_by",
      header: "Acknowledged By",
      sortable: true,
      render: (a) => (a.acknowledged_at === null ? <None /> : (a.acknowledged_by ?? "Someone")),
    },
    ...(status === "closed"
      ? [
          {
            key: "closed",
            header: "Closed",
            sortable: true,
            render: (a: AlertView) => dateTime(a.closed_at),
          },
          { key: "reason", header: "Why It Closed", render: closedBecause },
        ]
      : []),
  ];

  return (
    <DataTable
      // The tables have different columns, so widths of their own.
      id={["alerts", status, showCompany ? "all" : showDevice ? "company" : "device"].join("-")}
      label="Alerts"
      columns={columns}
      rows={alerts}
      rowKey={(a) => a.id}
      sort={sort}
      onSortChange={onSortChange}
      minWidth={showDevice ? "80rem" : "55rem"}
    />
  );
}
