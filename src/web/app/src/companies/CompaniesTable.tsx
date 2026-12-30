// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Anchor, Checkbox, Group, Tooltip } from "@mantine/core";
import { IconArchive, IconPencil } from "@tabler/icons-react";
import { Link } from "@tanstack/react-router";
import { useCan } from "../auth/guards";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { DateText } from "../components/DateText";
import type { CompanyView } from "./queries";

interface Props {
  companies: readonly CompanyView[];
  sort: SortState;
  onSortChange: (sort: SortState) => void;
  selected: ReadonlySet<string>;
  onSelectedChange: (selected: Set<string>) => void;
  onArchive: (companies: CompanyView[]) => void;
}

/** A page of companies: select, edit and archive. */
export function CompaniesTable({
  companies,
  sort,
  onSortChange,
  selected,
  onSelectedChange,
  onArchive,
}: Props) {
  const canEdit = useCan("companies.edit");
  const canArchive = useCan("companies.archive");

  const all = companies.length > 0 && companies.every((o) => selected.has(o.id));
  const some = companies.some((o) => selected.has(o.id));
  const toggle = (id: string) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelectedChange(next);
  };

  const columns: Column<CompanyView>[] = [
    {
      key: "select",
      header: "Select",
      width: "3rem",
      resizable: false,
      headerContent: (
        <Checkbox
          aria-label="Select all on this page"
          checked={all}
          indeterminate={some && !all}
          onChange={() => {
            onSelectedChange(all ? new Set() : new Set(companies.map((o) => o.id)));
          }}
        />
      ),
      render: (company) => (
        <Checkbox
          aria-label={`Select ${company.name}`}
          checked={selected.has(company.id)}
          onChange={() => {
            toggle(company.id);
          }}
        />
      ),
    },
    {
      key: "name",
      header: "Name",
      sortable: true,
      render: (company) => (
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          display="block"
          renderRoot={(props) => (
            <Link
              to="/companies/$shortId"
              params={{ shortId: String(company.short_id) }}
              {...props}
            />
          )}
        >
          {company.name}
        </Anchor>
      ),
    },
    {
      key: "sites",
      header: "Sites",
      width: "8rem",
      sortable: true,
      render: (company) => company.site_count,
    },
    {
      key: "devices",
      header: "Agents",
      width: "8rem",
      sortable: true,
      render: (company) => company.device_count,
    },
    {
      key: "created_at",
      header: "Created On",
      width: "9rem",
      sortable: true,
      render: (company) => <DateText iso={company.created_at} />,
    },
    {
      key: "updated_at",
      header: "Updated On",
      width: "9rem",
      sortable: true,
      render: (company) => <DateText iso={company.updated_at} />,
    },
    {
      key: "actions",
      header: "Actions",
      align: "right",
      width: "7rem",
      render: (company) => (
        <Group gap={4} justify="flex-end" wrap="nowrap">
          {canEdit && (
            <Tooltip label="Edit" openDelay={400}>
              <ActionIcon
                variant="subtle"
                color="gray"
                aria-label={`Edit ${company.name}`}
                renderRoot={(props) => (
                  <Link
                    to="/companies/$shortId/edit"
                    params={{ shortId: String(company.short_id) }}
                    {...props}
                  />
                )}
              >
                <IconPencil aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            </Tooltip>
          )}
          {canArchive && (
            <Tooltip label="Archive" openDelay={400}>
              <ActionIcon
                variant="subtle"
                color="red"
                aria-label={`Archive ${company.name}`}
                onClick={() => {
                  onArchive([company]);
                }}
              >
                <IconArchive aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            </Tooltip>
          )}
        </Group>
      ),
    },
  ];

  return (
    <DataTable
      id="companies"
      label="Companies"
      columns={columns}
      rows={companies}
      rowKey={(o) => o.id}
      sort={sort}
      onSortChange={onSortChange}
      minWidth="58rem"
    />
  );
}
