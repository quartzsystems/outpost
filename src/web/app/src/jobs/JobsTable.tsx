// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Group, Progress, Text, Tooltip } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import { DataTable, type Column } from "../components/DataTable";
import { useNow } from "../components/useNow";
import { dateTime } from "../devices/words";
import { failed, total, waiting, type JobView, type RunCounts } from "./queries";
import { parametersText, STATUS, STATUSES, targetText, tookText } from "./words";

/** How a job stands: a bar of what succeeded, failed and still waits. */
export function CountsBar({ counts }: { counts: RunCounts }) {
  const all = total(counts);
  const part = (n: number) => (all === 0 ? 0 : (n / all) * 100);
  const over = all - counts.succeeded - failed(counts) - waiting(counts);
  const words = STATUSES.filter((s) => counts[s] > 0).map(
    (s) => `${String(counts[s])} ${STATUS[s].toLowerCase()}`,
  );
  return (
    <Tooltip label={words.join(", ")} disabled={words.length === 0}>
      <Progress.Root size="lg" role="img" aria-label={words.join(", ")}>
        <Progress.Section value={part(counts.succeeded)} color="teal" />
        <Progress.Section value={part(failed(counts))} color="red" />
        <Progress.Section value={part(over)} color="yellow" />
        <Progress.Section value={part(waiting(counts))} color="blue" animated />
      </Progress.Root>
    </Tooltip>
  );
}

/** Who or which scheduled task started a job. */
export function StartedBy({ job }: { job: JobView }) {
  const { schedule } = job;
  if (schedule === null) return job.started_by?.name ?? "Someone";
  return (
    <Anchor
      size="sm"
      renderRoot={(props) => (
        <Link
          to="/scheduled-tasks/$shortId"
          params={{ shortId: String(schedule.short_id) }}
          {...props}
        />
      )}
    >
      {schedule.name}
    </Anchor>
  );
}

const line = (text: string) => (
  <Text size="sm" truncate title={text}>
    {text}
  </Text>
);

/** Jobs, in the order given. */
export function JobsTable({
  id,
  jobs,
  showTask = true,
}: {
  id: string;
  jobs: readonly JobView[];
  showTask?: boolean;
}) {
  const now = useNow(jobs.some((j) => j.finished_at === null));
  const link = (job: JobView, text: string) => (
    <Anchor
      size="sm"
      fw={500}
      c="inherit"
      truncate
      display="block"
      renderRoot={(props) => (
        <Link to="/task-history/$shortId" params={{ shortId: String(job.short_id) }} {...props} />
      )}
    >
      {text}
    </Anchor>
  );
  const task: Column<JobView> = {
    key: "task",
    header: "Task",
    render: (j) => link(j, j.task_name),
  };
  const started: Column<JobView> = {
    key: "started",
    header: "Started",
    width: "12rem",
    render: (j) => {
      const at = dateTime(j.created_at) ?? "";
      return showTask ? at : link(j, at);
    },
  };
  const columns: Column<JobView>[] = [
    ...(showTask ? [task, started] : [started]),
    { key: "by", header: "Started By", render: (j) => <StartedBy job={j} /> },
    { key: "targets", header: "Targets", render: (j) => line(targetText(j, total(j.counts))) },
    {
      key: "parameters",
      header: "Parameters",
      render: (j) =>
        j.parameters.length === 0 ? (
          <Text span size="sm" c="dimmed">
            —
          </Text>
        ) : (
          line(parametersText(j.parameters))
        ),
    },
    {
      key: "result",
      header: "Result",
      width: "11rem",
      render: (j) => <CountsBar counts={j.counts} />,
    },
    {
      key: "duration",
      header: "Duration",
      width: "8rem",
      render: (j) => (
        <Group gap={4} wrap="nowrap">
          <Text size="sm" c={j.finished_at === null ? "dimmed" : undefined}>
            {tookText(j.created_at, j.finished_at, now)}
          </Text>
        </Group>
      ),
    },
  ];
  return (
    <DataTable
      id={id}
      label="Jobs"
      columns={columns}
      rows={jobs}
      rowKey={(j) => j.id}
      // The newest first, as the server has them.
      sort={null}
      onSortChange={() => undefined}
      minWidth="64rem"
    />
  );
}
