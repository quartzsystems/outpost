// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Badge, Button, Group, Stack, Switch, Tabs, Text, TextInput, Title } from "@mantine/core";
import { IconPlus, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import { DataTable, type Column } from "../components/DataTable";
import { ErrorAlert, Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { dateTime } from "../devices/words";
import { RunModal } from "../jobs/RunModal";
import { LastResult, scheduledTargetText } from "./LastResult";
import { scheduledTasksQueryOptions, usePauseScheduledTask, type ScheduledTask } from "./queries";
import { scheduleText } from "./words";

const dash = (
  <Text span size="sm" c="dimmed">
    —
  </Text>
);

/** Every scheduled task the user may see. */
export function ScheduledTasksPage() {
  usePageTitle("Scheduled Tasks");
  const canRun = useCan("scripts.run");
  // The next and last times move by themselves.
  const entries = useQuery({ ...scheduledTasksQueryOptions, refetchInterval: 30_000 });
  const pause = usePauseScheduledTask();
  const [search, setSearch] = useState("");
  const [tab, setTab] = useState<"active" | "finished">("active");
  const [adding, setAdding] = useState(false);

  const all = entries.data ?? [];
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const of = (finished: boolean) => all.filter((e) => (e.finished_at !== null) === finished);
  const shown = of(tab === "finished").filter((e) => {
    const text = `${e.name} ${e.task_name} ${scheduledTargetText(e)} ${e.saved_by.name}`;
    return words.every((w) => text.toLowerCase().includes(w));
  });

  const columns: Column<ScheduledTask>[] = [
    {
      key: "name",
      header: "Name",
      sortValue: (e) => e.name,
      render: (e) => (
        <Group gap="xs" wrap="nowrap">
          <Anchor
            size="sm"
            fw={500}
            c="inherit"
            truncate
            renderRoot={(props) => (
              <Link
                to="/scheduled-tasks/$shortId"
                params={{ shortId: String(e.short_id) }}
                {...props}
              />
            )}
          >
            {e.name}
          </Anchor>
          {e.paused && e.pause_reason !== null && (
            <Badge
              variant="light"
              color="red"
              size="sm"
              title={e.pause_reason}
              style={{ flex: "none" }}
            >
              Paused itself
            </Badge>
          )}
        </Group>
      ),
    },
    { key: "task", header: "Task", sortValue: (e) => e.task_name, render: (e) => e.task_name },
    {
      key: "targets",
      header: "Targets",
      sortValue: scheduledTargetText,
      render: scheduledTargetText,
    },
    {
      key: "when",
      header: "When",
      width: "16rem",
      render: (e) => {
        const text = scheduleText(e.schedule, e.time_zone);
        return (
          <Text size="sm" truncate title={text}>
            {text}
          </Text>
        );
      },
    },
    ...(tab === "active"
      ? [
          {
            key: "next",
            header: "Next Run",
            sortValue: (e: ScheduledTask) => (e.paused ? "~" : (e.next_at ?? "~")),
            render: (e: ScheduledTask) => (e.paused ? "Paused" : (dateTime(e.next_at) ?? dash)),
          },
        ]
      : []),
    {
      key: "last",
      header: "Last Run",
      sortValue: (e) => e.last_at ?? "",
      render: (e) => dateTime(e.last_at) ?? dash,
    },
    {
      key: "result",
      header: "Last Result",
      width: "9rem",
      render: (e) => <LastResult job={e.last_job} />,
    },
    {
      key: "by",
      header: "Saved By",
      sortValue: (e) => e.saved_by.name,
      render: (e) => e.saved_by.name,
    },
    ...(tab === "active"
      ? [
          {
            key: "active",
            sticky: true,
            header: "Active",
            width: "5rem",
            render: (e: ScheduledTask) => (
              <Switch
                size="sm"
                aria-label={`${e.name} is active`}
                disabled={!canRun || (pause.isPending && pause.variables.id === e.id)}
                checked={!e.paused}
                onChange={(event) => {
                  pause.mutate({ id: e.id, paused: !event.currentTarget.checked });
                }}
              />
            ),
          },
        ]
      : []),
  ];

  return (
    <Stack gap="md">
      <Group gap="lg">
        <Title order={1}>Scheduled Tasks</Title>
        <Counts total={all.length} filtered={words.length === 0 ? 0 : shown.length} selected={0} />
      </Group>
      {canRun && (
        <Group>
          <Button
            leftSection={<IconPlus aria-hidden size="1rem" />}
            onClick={() => {
              setAdding(true);
            }}
          >
            Schedule Task
          </Button>
        </Group>
      )}
      <Group gap="sm" wrap="nowrap">
        <TextInput
          aria-label="Search scheduled tasks"
          placeholder="Search by name, task, target or person"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          maw="30rem"
          style={{ flex: 1 }}
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
          }}
        />
        <Tabs
          value={tab}
          ml="auto"
          onChange={(v) => {
            setTab(v === "finished" ? "finished" : "active");
          }}
        >
          <Tabs.List aria-label="Which">
            <Tabs.Tab value="active">Active</Tabs.Tab>
            <Tabs.Tab value="finished">Finished</Tabs.Tab>
          </Tabs.List>
        </Tabs>
      </Group>
      {pause.isError && <ErrorAlert>{pause.error.message}</ErrorAlert>}
      {entries.data === undefined ? (
        <Pending what="The list" error={entries.error} />
      ) : shown.length === 0 ? (
        <Text size="sm" c="dimmed">
          {words.length > 0
            ? "None match."
            : tab === "active"
              ? "Nothing is scheduled."
              : "None have finished."}
        </Text>
      ) : (
        <DataTable
          key={tab}
          id={`scheduled-tasks-${tab}`}
          label="Scheduled tasks"
          columns={columns}
          rows={shown}
          rowKey={(e) => e.id}
          defaultSort={
            tab === "active"
              ? { key: "next", direction: "asc" }
              : { key: "last", direction: "desc" }
          }
          minWidth="70rem"
        />
      )}
      <RunModal
        opened={adding}
        schedule
        onClose={() => {
          setAdding(false);
        }}
      />
    </Stack>
  );
}
