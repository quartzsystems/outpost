// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Pagination, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import {
  classificationColumn,
  companyColumn,
  deviceColumn,
  finishedColumn,
  installedByColumn,
  kbColumn,
  resultColumn,
  severityColumn,
  siteColumn,
  titleColumn,
} from "./columns";
import { updateHistoryQueryOptions, type UpdateHistoryFilter, type UpdateInstall } from "./queries";

const PAGE_SIZE = 50;

/** The newest are always first. */
const plain = (columns: Column<UpdateInstall>[]) =>
  columns.map((c) => ({ ...c, sortable: false }));

const EVERYWHERE = plain([
  kbColumn,
  titleColumn,
  deviceColumn,
  companyColumn,
  siteColumn,
  classificationColumn,
  resultColumn,
  installedByColumn,
  finishedColumn,
]);

const ON_A_DEVICE = plain([
  kbColumn,
  titleColumn,
  resultColumn,
  classificationColumn,
  severityColumn,
  installedByColumn,
  finishedColumn,
]);

/** What was installed, the newest first. */
export function HistoryTable({
  filter,
  page,
  onPage,
  none,
}: {
  filter: Omit<UpdateHistoryFilter, "offset" | "limit">;
  page: number;
  onPage: (page: number) => void;
  /** What to say when there is nothing. */
  none: string;
}) {
  const list = useQuery(
    updateHistoryQueryOptions({ ...filter, offset: (page - 1) * PAGE_SIZE, limit: PAGE_SIZE }),
  );
  if (list.data === undefined) return <Pending what="The history" error={list.error} />;
  const pages = Math.max(1, Math.ceil(list.data.matching / PAGE_SIZE));
  const ofDevice = filter.device_id !== undefined;
  return (
    <Stack gap="md">
      {list.data.items.length === 0 ? (
        <Text size="sm" c="dimmed">
          {none}
        </Text>
      ) : (
        <DataTable
          id={ofDevice ? "device-update-history" : "update-history"}
          label="Update History"
          columns={ofDevice ? ON_A_DEVICE : EVERYWHERE}
          rows={list.data.items}
          rowKey={(i) => i.id}
          sort={null}
          minWidth={ofDevice ? "76rem" : "100rem"}
        />
      )}
      {(pages > 1 || page > 1) && (
        <Group justify="center">
          <Pagination total={pages} value={page} onChange={onPage} />
        </Group>
      )}
    </Stack>
  );
}
