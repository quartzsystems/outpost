// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Button, Group, Stack, Text } from "@mantine/core";
import { IconPlayerPlay } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import { useNow } from "../components/useNow";
import type { DeviceView } from "../devices/queries";
import { dateTime } from "../devices/words";
import { OutputLink, RunStatusCell } from "./JobPage";
import { deviceRunsQueryOptions, isOver, type RunView } from "./queries";
import { RunModal } from "./RunModal";
import { tookText } from "./words";

const PAGE_SIZE = 50;

/** What ran on a device. */
export function DeviceTasks({ device }: { device: DeviceView }) {
  const canRun = useCan("scripts.run") && device.archived_at === null;
  const [offset, setOffset] = useState(0);
  const [running, setRunning] = useState(false);
  const runs = useQuery(deviceRunsQueryOptions(device.id, offset, PAGE_SIZE));
  const now = useNow(runs.data?.some((r) => !isOver(r.status)) ?? false);
  const columns: Column<RunView>[] = [
    {
      key: "task",
      header: "Task",
      render: (r) => (
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          display="block"
          renderRoot={(props) => (
            <Link
              to="/task-history/$shortId"
              params={{ shortId: String(r.job_short_id) }}
              {...props}
            />
          )}
        >
          {r.task_name}
        </Anchor>
      ),
    },
    { key: "asked", header: "Started", width: "12rem", render: (r) => dateTime(r.created_at) },
    {
      key: "by",
      header: "Started By",
      render: (r) => (
        <Text size="sm" truncate>
          {r.started_by}
          {r.scheduled && (
            <Text span size="sm" c="dimmed">
              {" "}
              (scheduled)
            </Text>
          )}
        </Text>
      ),
    },
    { key: "status", header: "Status", render: (r) => <RunStatusCell run={r} /> },
    { key: "exit_code", header: "Exit Code", width: "7rem", render: (r) => r.exit_code },
    {
      key: "duration",
      header: "Duration",
      width: "8rem",
      render: (r) => tookText(r.started_at, r.finished_at, now),
    },
    { key: "output", header: "Output", width: "6rem", render: (r) => <OutputLink run={r} /> },
  ];
  return (
    <Stack gap="md">
      {canRun && (
        <Group>
          <Button
            variant="default"
            leftSection={<IconPlayerPlay aria-hidden size="1rem" />}
            onClick={() => {
              setRunning(true);
            }}
          >
            Run Task
          </Button>
        </Group>
      )}
      {runs.data === undefined ? (
        <Pending what="The list" error={runs.error} />
      ) : runs.data.length === 0 && offset === 0 ? (
        <Text size="sm" c="dimmed">
          No task has run on it yet.
        </Text>
      ) : (
        <DataTable
          id="device-tasks"
          label="Tasks"
          columns={columns}
          rows={runs.data}
          rowKey={(r) => r.id}
          minWidth="56rem"
        />
      )}
      {(offset > 0 || runs.data?.length === PAGE_SIZE) && (
        <Group justify="center" gap="sm">
          <Button
            variant="default"
            size="xs"
            disabled={offset === 0}
            onClick={() => {
              setOffset(Math.max(0, offset - PAGE_SIZE));
            }}
          >
            Newer
          </Button>
          <Button
            variant="default"
            size="xs"
            disabled={runs.data?.length !== PAGE_SIZE}
            onClick={() => {
              setOffset(offset + PAGE_SIZE);
            }}
          >
            Older
          </Button>
        </Group>
      )}
      <RunModal
        opened={running}
        devices={[device]}
        onClose={() => {
          setRunning(false);
        }}
      />
    </Stack>
  );
}
