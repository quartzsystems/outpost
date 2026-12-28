// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Anchor,
  Button,
  Group,
  Menu,
  Modal,
  Stack,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import {
  IconChevronDown,
  IconCopy,
  IconDots,
  IconPencil,
  IconPlayerPlay,
  IconSearch,
  IconTrash,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import { DataTable, type Column } from "../components/DataTable";
import { ErrorAlert, Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { dateTime } from "../devices/words";
import { RunModal } from "../jobs/RunModal";
import { DeleteTask } from "./DeleteTask";
import { tasksQueryOptions, useDuplicateTask, type TaskItem } from "./queries";
import { useCanManageTasks } from "./useCanManageTasks";
import { KIND, KINDS, systemsText } from "./words";

/** Every task there is. */
export function TasksPage() {
  usePageTitle("Tasks");
  const navigate = useNavigate();
  const canManage = useCanManageTasks();
  const canRun = useCan("scripts.run");
  const tasks = useQuery(tasksQueryOptions);
  const duplicate = useDuplicateTask();
  const [search, setSearch] = useState("");
  const [running, setRunning] = useState<TaskItem | null>(null);
  const [deleting, setDeleting] = useState<TaskItem | null>(null);

  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const all = tasks.data ?? [];
  const shown = all.filter((t) => {
    const text = `${t.name} ${t.description} ${KIND[t.kind]}`.toLowerCase();
    return words.every((w) => text.includes(w));
  });

  const columns: Column<TaskItem>[] = [
    {
      key: "name",
      header: "Name",
      sortValue: (t) => t.name,
      render: (t) => (
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          display="block"
          title={t.description === "" ? undefined : t.description}
          renderRoot={(props) => (
            <Link to="/tasks/$shortId" params={{ shortId: String(t.short_id) }} {...props} />
          )}
        >
          {t.name}
        </Anchor>
      ),
    },
    {
      key: "kind",
      header: "Kind",
      width: "9rem",
      sortValue: (t) => KIND[t.kind],
      render: (t) => KIND[t.kind],
    },
    {
      key: "systems",
      header: "Systems",
      width: "13rem",
      sortValue: (t) => systemsText(t.systems),
      render: (t) => systemsText(t.systems),
    },
    {
      key: "changed",
      header: "Last Changed",
      sortValue: (t) => t.saved_at,
      render: (t) => (
        <Text size="sm" truncate>
          {dateTime(t.saved_at)}
          {t.saved_by !== null && (
            <Text span size="sm" c="dimmed">
              {" "}
              by {t.saved_by}
            </Text>
          )}
        </Text>
      ),
    },
    {
      key: "last_run",
      header: "Last Run",
      width: "12rem",
      sortValue: (t) => t.last_run_at ?? "",
      render: (t) =>
        dateTime(t.last_run_at) ?? (
          <Text span size="sm" c="dimmed">
            Never
          </Text>
        ),
    },
    {
      key: "actions",
      header: "Actions",
      align: "right",
      width: "5rem",
      render: (t) => (
        <Menu position="bottom-end" withinPortal>
          <Menu.Target>
            <ActionIcon variant="subtle" color="gray" aria-label={`Actions for ${t.name}`}>
              <IconDots aria-hidden size="1rem" />
            </ActionIcon>
          </Menu.Target>
          <Menu.Dropdown>
            {canRun && (
              <Menu.Item
                leftSection={<IconPlayerPlay aria-hidden size="1rem" stroke={1.75} />}
                onClick={() => {
                  setRunning(t);
                }}
              >
                Run
              </Menu.Item>
            )}
            <Menu.Item
              leftSection={<IconPencil aria-hidden size="1rem" stroke={1.75} />}
              onClick={() => {
                void navigate({ to: "/tasks/$shortId", params: { shortId: String(t.short_id) } });
              }}
            >
              {canManage ? "Edit" : "Open"}
            </Menu.Item>
            {canManage && (
              <>
                <Menu.Item
                  leftSection={<IconCopy aria-hidden size="1rem" stroke={1.75} />}
                  onClick={() => {
                    duplicate.mutate(t.id, {
                      onSuccess: (copy) => {
                        void navigate({
                          to: "/tasks/$shortId",
                          params: { shortId: String(copy.short_id) },
                        });
                      },
                    });
                  }}
                >
                  Duplicate
                </Menu.Item>
                <Menu.Item
                  color="red"
                  leftSection={<IconTrash aria-hidden size="1rem" stroke={1.75} />}
                  onClick={() => {
                    setDeleting(t);
                  }}
                >
                  Delete
                </Menu.Item>
              </>
            )}
          </Menu.Dropdown>
        </Menu>
      ),
    },
  ];

  return (
    <Stack gap="md">
      <Group gap="lg">
        <Title order={1}>Tasks</Title>
        <Counts
          total={all.length}
          filtered={words.length === 0 ? 0 : shown.length}
          selected={0}
        />
      </Group>
      {canManage && (
        <Group>
          <Menu position="bottom-start">
            <Menu.Target>
              <Button rightSection={<IconChevronDown aria-hidden size="1rem" />}>Add</Button>
            </Menu.Target>
            <Menu.Dropdown miw="10rem">
              {KINDS.map((kind) => (
                <Menu.Item
                  key={kind}
                  onClick={() => {
                    void navigate({ to: "/tasks/new", search: { kind } });
                  }}
                >
                  {KIND[kind]}
                </Menu.Item>
              ))}
            </Menu.Dropdown>
          </Menu>
        </Group>
      )}
      <TextInput
        aria-label="Search tasks"
        placeholder="Search by name, description or kind"
        leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
        maw="30rem"
        value={search}
        onChange={(e) => {
          setSearch(e.currentTarget.value);
        }}
      />
      {duplicate.isError && <ErrorAlert>{duplicate.error.message}</ErrorAlert>}
      {tasks.data === undefined ? (
        <Pending what="The list" error={tasks.error} />
      ) : all.length === 0 ? (
        <Text size="sm" c="dimmed">
          No tasks yet.{canManage ? " Choose Add to write the first one." : ""}
        </Text>
      ) : shown.length === 0 ? (
        <Text size="sm" c="dimmed">
          No tasks match &ldquo;{search.trim()}&rdquo;.
        </Text>
      ) : (
        <DataTable
          id="tasks"
          label="Tasks"
          columns={columns}
          rows={shown}
          rowKey={(t) => t.id}
          defaultSort={{ key: "name", direction: "asc" }}
          minWidth="60rem"
        />
      )}
      <RunModal
        opened={running !== null}
        task={running?.id}
        onClose={() => {
          setRunning(null);
        }}
      />
      <Modal
        opened={deleting !== null}
        onClose={() => {
          setDeleting(null);
        }}
        title="Delete Task"
        centered
      >
        {deleting !== null && (
          <DeleteTask
            task={deleting}
            onClose={() => {
              setDeleting(null);
            }}
            onDeleted={() => {
              setDeleting(null);
              void tasks.refetch();
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}
