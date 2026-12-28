// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Badge, Button, Group, Modal, Select, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { DataTable, type Column } from "../components/DataTable";
import { ErrorAlert, Pending } from "../components/States";
import { dateTime } from "../devices/words";
import { diffLines, type DiffLine } from "./diff";
import {
  taskVersionQueryOptions,
  taskVersionsQueryOptions,
  useRestoreTask,
  type TaskVersion,
  type TaskView,
} from "./queries";
import classes from "./VersionsTab.module.css";
import { taskText } from "./words";

/** Every version of a task: to read, to compare and to restore. */
export function VersionsTab({
  task,
  canRestore,
  onRestored,
}: {
  task: TaskView;
  canRestore: boolean;
  onRestored: (task: TaskView) => void;
}) {
  const versions = useQuery(taskVersionsQueryOptions(task.id));
  const restore = useRestoreTask();
  const [open, setOpen] = useState<TaskVersion | null>(null);
  if (versions.data === undefined) return <Pending what="The versions" error={versions.error} />;
  const columns: Column<TaskVersion>[] = [
    {
      key: "version",
      header: "Version",
      width: "10rem",
      render: (v) => (
        <Group gap="xs" wrap="nowrap">
          <Text size="sm" fw={500}>
            {v.version}
          </Text>
          {v.version === task.version && (
            <Badge variant="light" size="sm">
              Latest
            </Badge>
          )}
        </Group>
      ),
    },
    { key: "saved", header: "Saved", width: "13rem", render: (v) => dateTime(v.saved_at) },
    { key: "by", header: "By", render: (v) => v.saved_by ?? "Someone" },
    {
      key: "name",
      header: "Name",
      render: (v) => (
        <Text size="sm" truncate>
          {v.name}
          {v.restored_from !== null && (
            <Text span size="sm" c="dimmed">
              {" "}
              (restored from version {v.restored_from})
            </Text>
          )}
        </Text>
      ),
    },
    {
      key: "actions",
      header: "Actions",
      align: "right",
      width: "13rem",
      render: (v) => (
        <Group gap="xs" justify="flex-end" wrap="nowrap">
          <Button
            variant="default"
            size="compact-sm"
            aria-label={`View version ${String(v.version)}`}
            onClick={() => {
              setOpen(v);
            }}
          >
            View
          </Button>
          {canRestore && v.version !== task.version && (
            <Button
              variant="default"
              size="compact-sm"
              aria-label={`Restore version ${String(v.version)}`}
              loading={restore.isPending && restore.variables.version === v.version}
              onClick={() => {
                restore.mutate({ id: task.id, version: v.version }, { onSuccess: onRestored });
              }}
            >
              Restore
            </Button>
          )}
        </Group>
      ),
    },
  ];
  return (
    <Stack gap="md">
      {restore.isError && <ErrorAlert>{restore.error.message}</ErrorAlert>}
      <DataTable
        id="task-versions"
        label="Versions"
        columns={columns}
        rows={versions.data}
        rowKey={(v) => v.id}
      />
      <Modal
        opened={open !== null}
        onClose={() => {
          setOpen(null);
        }}
        title={open === null ? "" : `Version ${String(open.version)}`}
        size="72rem"
        centered
      >
        {open !== null && (
          <Compare
            task={task.id}
            version={open.version}
            others={versions.data.map((v) => v.version).filter((v) => v !== open.version)}
          />
        )}
      </Modal>
    </Stack>
  );
}

function Compare({
  task,
  version,
  others,
}: {
  task: string;
  version: number;
  others: readonly number[];
}) {
  // What this version changed is what most look for.
  const [before, setBefore] = useState<string | null>(
    others.includes(version - 1) ? String(version - 1) : null,
  );
  const shown = useQuery(taskVersionQueryOptions(task, version));
  const other = useQuery({
    ...taskVersionQueryOptions(task, Number(before)),
    enabled: before !== null,
  });
  const from = before === null ? null : other.data;
  const lines = useMemo((): DiffLine[] | null => {
    if (shown.data === undefined || from === undefined) return null;
    const text = taskText(shown.data);
    return from === null
      ? text.split("\n").map((line) => ({ kind: "same", text: line }))
      : diffLines(taskText(from), text);
  }, [shown.data, from]);
  return (
    <Stack gap="md">
      <Select
        label="Compare With"
        placeholder="None"
        clearable
        maw="16rem"
        data={others.map((v) => ({ value: String(v), label: `Version ${String(v)}` }))}
        value={before}
        onChange={setBefore}
      />
      {lines === null ? (
        <Pending what="The version" error={shown.error ?? other.error} />
      ) : (
        <>
          {before !== null && lines.every((l) => l.kind === "same") && (
            <Text size="sm" c="dimmed">
              They are the same.
            </Text>
          )}
          <pre className={classes.text} tabIndex={0} aria-label="Contents">
            <span className={classes.lines}>
              {lines.map((l, i) => (
                <span key={i} className={classes.line} data-kind={l.kind}>
                  {l.text}
                </span>
              ))}
            </span>
          </pre>
        </>
      )}
    </Stack>
  );
}
