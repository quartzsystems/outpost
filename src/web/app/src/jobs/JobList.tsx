// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Pagination, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { Pending } from "../components/States";
import { JobsTable } from "./JobsTable";
import { jobPageQueryOptions, type JobFilter } from "./queries";

const PAGE_SIZE = 50;
const COUNT = new Intl.NumberFormat();

/** A page of the jobs that fit a filter, the newest first. */
export function JobList({
  id,
  filter,
  page,
  onPage,
  showTask,
  none,
}: {
  /** Names the table for remembering its column widths. */
  id: string;
  filter: Omit<JobFilter, "offset" | "limit">;
  page: number;
  onPage: (page: number) => void;
  showTask?: boolean;
  /** Said when there are none. */
  none: string;
}) {
  const jobs = useQuery(
    jobPageQueryOptions({ ...filter, offset: (page - 1) * PAGE_SIZE, limit: PAGE_SIZE }),
  );
  if (jobs.data === undefined) return <Pending what="The history" error={jobs.error} />;
  const { items, matching } = jobs.data;
  const pages = Math.max(1, Math.ceil(matching / PAGE_SIZE));
  return (
    <Stack gap="md">
      <Text size="sm" c="dimmed" aria-live="polite">
        {matching === 0 ? none : `${COUNT.format(matching)} ${matching === 1 ? "entry" : "entries"}`}
      </Text>
      {items.length > 0 && <JobsTable id={id} jobs={items} showTask={showTask} />}
      {(pages > 1 || page > 1) && (
        <Group justify="center">
          <Pagination total={pages} value={page} onChange={onPage} />
        </Group>
      )}
    </Stack>
  );
}
