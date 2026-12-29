// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Badge, Checkbox, Group, Text, Tooltip } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { Column } from "../components/DataTable";
import { dateTime } from "../devices/words";
import { classificationLabel } from "../policies/updateWords";
import type { DeviceUpdate, UpdateInstall } from "./queries";
import { codeText, installedByText, kbText, STATUS, STATUS_COLOR } from "./words";

// What the tables of updates have in common.

type Update = Pick<DeviceUpdate, "kb" | "title" | "support_url" | "classification" | "severity">;
type Where = Pick<
  DeviceUpdate | UpdateInstall,
  "device_short_id" | "device_name" | "company" | "site_name"
>;

/** A checkbox for each row, and one for all that may be chosen. */
export function selectColumn<T>({
  rows,
  rowKey,
  name,
  can = () => true,
  selected,
  onChange,
}: {
  rows: readonly T[];
  rowKey: (row: T) => string;
  name: (row: T) => string;
  can?: (row: T) => boolean;
  selected: ReadonlySet<string>;
  onChange: (selected: ReadonlySet<string>) => void;
}): Column<T> {
  const open = rows.filter(can).map(rowKey);
  const on = open.filter((k) => selected.has(k)).length;
  return {
    key: "select",
    header: "Select",
    width: "3rem",
    resizable: false,
    headerContent: (
      <Checkbox
        aria-label="Select all shown"
        disabled={open.length === 0}
        checked={on > 0 && on === open.length}
        indeterminate={on > 0 && on < open.length}
        onChange={() => {
          onChange(on === open.length ? new Set() : new Set(open));
        }}
      />
    ),
    render: (row) => (
      <Checkbox
        aria-label={`Select ${name(row)}`}
        disabled={!can(row)}
        checked={can(row) && selected.has(rowKey(row))}
        onChange={() => {
          const next = new Set(selected);
          if (!next.delete(rowKey(row))) next.add(rowKey(row));
          onChange(next);
        }}
      />
    ),
  };
}

export const kbColumn: Column<Update> = {
  key: "kb",
  header: "KB",
  width: "7.5rem",
  sortable: true,
  render: (u) =>
    u.kb === null ? null : u.support_url === "" ? (
      kbText(u.kb)
    ) : (
      <Anchor size="sm" href={u.support_url} target="_blank" rel="noreferrer">
        {kbText(u.kb)}
      </Anchor>
    ),
};

export const titleColumn: Column<Update> = {
  key: "title",
  header: "Title",
  width: "24rem",
  sortable: true,
  render: (u) => (
    <Text size="sm" truncate title={u.title}>
      {u.title}
    </Text>
  ),
};

export const deviceColumn: Column<Where> = {
  key: "device",
  header: "Device",
  sortable: true,
  render: (u) => (
    <Anchor
      size="sm"
      truncate
      display="block"
      renderRoot={(props) => (
        <Link to="/devices/$shortId" params={{ shortId: String(u.device_short_id) }} {...props} />
      )}
    >
      {u.device_name}
    </Anchor>
  ),
};

export const companyColumn: Column<Where> = {
  key: "company",
  header: "Company",
  sortable: true,
  render: (u) => (
    <Anchor
      size="sm"
      truncate
      display="block"
      renderRoot={(props) => (
        <Link
          to="/companies/$shortId"
          params={{ shortId: String(u.company.short_id) }}
          {...props}
        />
      )}
    >
      {u.company.name}
    </Anchor>
  ),
};

export const siteColumn: Column<Where> = {
  key: "site",
  header: "Site",
  sortable: true,
  render: (u) => u.site_name,
};

export const classificationColumn: Column<Update> = {
  key: "classification",
  header: "Classification",
  width: "11rem",
  sortable: true,
  render: (u) => classificationLabel(u.classification),
};

export const severityColumn: Column<Update> = {
  key: "severity",
  header: "Severity",
  width: "7.5rem",
  sortable: true,
  render: (u) => u.severity,
};

export const installedByColumn: Column<Pick<DeviceUpdate, "installed_by" | "installer">> = {
  key: "installed_by",
  header: "Installed By",
  width: "12rem",
  sortable: true,
  render: installedByText,
};

/** Why it stands so, for whoever wonders. */
function statusNote(u: DeviceUpdate): string | null {
  if (u.status === "excluded") return `By ${u.excluded_by.join(", ")}`;
  if (u.restart_needed) return "Installed, and waiting for a restart";
  if (u.failed_at === null) return null;
  return [`Failed ${dateTime(u.failed_at) ?? ""}`, codeText(u.error_code), u.error]
    .filter((part) => part !== null && part !== "")
    .join(". ");
}

export const statusColumn: Column<DeviceUpdate> = {
  key: "status",
  header: "Status",
  width: "10rem",
  sortable: true,
  render: (u) => {
    const note = statusNote(u);
    const badge = (
      <Badge variant="light" color={STATUS_COLOR[u.status]}>
        {STATUS[u.status]}
      </Badge>
    );
    if (note === null) return badge;
    return (
      <Tooltip label={note} multiline maw="24rem">
        <Group gap={6} wrap="nowrap" aria-label={`${STATUS[u.status]}. ${note}`}>
          {badge}
          <Text span size="xs" c={u.failed_at === null ? "dimmed" : "red"}>
            {u.failed_at !== null ? "Failed" : u.restart_needed ? "Restart" : ""}
          </Text>
        </Group>
      </Tooltip>
    );
  },
};

export const resultColumn: Column<UpdateInstall> = {
  key: "result",
  header: "Result",
  width: "14rem",
  render: (i) => {
    if (i.result === "succeeded") {
      const restart = i.restart_needed ? (i.restarted ? "restarted since" : "needs a restart") : "";
      return (
        <Group gap={6} wrap="nowrap">
          <Badge variant="light" color="teal">
            Succeeded
          </Badge>
          <Text span size="xs" c="dimmed" truncate>
            {restart}
          </Text>
        </Group>
      );
    }
    const why = [codeText(i.error_code), i.error].filter((t) => t !== null && t !== "").join(": ");
    return (
      <Group gap={6} wrap="nowrap">
        <Badge variant="light" color="red" style={{ flex: "none" }}>
          Failed
        </Badge>
        <Text span size="xs" truncate title={why}>
          {why}
        </Text>
      </Group>
    );
  },
};

export const finishedColumn: Column<UpdateInstall> = {
  key: "finished",
  header: "Finished",
  width: "12rem",
  render: (i) => dateTime(i.finished_at),
};
