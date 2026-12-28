// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Checkbox,
  Group,
  Modal,
  Paper,
  Stack,
  Tabs,
  Text,
  Textarea,
  TextInput,
  Title,
} from "@mantine/core";
import { IconCheck, IconPlayerPlay, IconTrash } from "@tabler/icons-react";
import { useBlocker, useNavigate } from "@tanstack/react-router";
import { useRef, useState } from "react";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { ErrorAlert, Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { JobList } from "../jobs/JobList";
import { RunModal } from "../jobs/RunModal";
import { CodeEditor } from "./CodeEditor";
import { useCurrentTask } from "./currentTask";
import { DeleteTask } from "./DeleteTask";
import { DurationInput } from "./DurationInput";
import { ParametersPanel } from "./ParametersPanel";
import { useSaveTask, type SaveTask, type TaskKind, type TaskView } from "./queries";
import { RowList } from "./RowList";
import { useCanManageTasks } from "./useCanManageTasks";
import { variablesOf } from "./variables";
import { VersionsTab } from "./VersionsTab";
import { KIND, SYSTEM, SYSTEMS_OF, systemsText } from "./words";

/** A task that is there. */
export function TaskPage() {
  const { data: task, error } = useCurrentTask();
  usePageTitle(task?.name ?? "Task");
  if (task === undefined) return <Pending what="The task" error={error} />;
  return <Task key={task.id} task={task} kind={task.content.kind} />;
}

/** One that is being written. */
export function NewTaskPage({ kind }: { kind: TaskKind }) {
  usePageTitle(`New ${KIND[kind]} Task`);
  return <Task key={kind} task={null} kind={kind} />;
}

const newTask = (kind: TaskKind): SaveTask => ({
  name: "",
  description: "",
  systems: [...SYSTEMS_OF[kind]],
  timeout_seconds: 600,
  content:
    kind === "editor"
      ? { kind, document: { format: 1, parameters: [], rows: [] } }
      : { kind, script: "" },
});

const valuesOf = (t: TaskView): SaveTask => ({
  name: t.name,
  description: t.description,
  systems: t.systems,
  timeout_seconds: t.timeout_seconds,
  content: t.content,
});

function group<K>(entries: readonly (readonly [K, string])[]): Map<K, string[]> {
  const out = new Map<K, string[]>();
  for (const [key, text] of entries) out.set(key, [...(out.get(key) ?? []), text]);
  return out;
}

function Task({ task, kind }: { task: TaskView | null; kind: TaskKind }) {
  const navigate = useNavigate();
  const canManage = useCanManageTasks();
  const canRun = useCan("scripts.run");
  const save = useSaveTask();
  // What the draft began as; a newer version replaces both while nothing is changed.
  const [base, setBase] = useState(task);
  const [draft, setDraft] = useState(() => (task === null ? newTask(kind) : valuesOf(task)));
  const [justSaved, setJustSaved] = useState(false);
  const [running, setRunning] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const leaving = useRef(false);

  const dirty = JSON.stringify(draft) !== JSON.stringify(base === null ? newTask(kind) : valuesOf(base));
  const newer = task !== null && base !== null && task.version > base.version;
  if (newer && !dirty) {
    setBase(task);
    setDraft(valuesOf(task));
  }

  const blocker = useBlocker({
    shouldBlockFn: () => dirty && !leaving.current,
    enableBeforeUnload: () => dirty && !leaving.current,
    withResolver: true,
  });

  const set = (by: Partial<SaveTask>) => {
    setDraft((d) => ({ ...d, ...by }));
    setJustSaved(false);
  };
  const take = (saved: TaskView) => {
    setBase(saved);
    setDraft(valuesOf(saved));
    save.reset();
  };
  const submit = () => {
    save.mutate(
      { id: task?.id ?? null, body: draft },
      {
        onSuccess: (saved) => {
          if (task === null) {
            leaving.current = true;
            void navigate({
              to: "/tasks/$shortId",
              params: { shortId: String(saved.short_id) },
              replace: true,
            });
            return;
          }
          take(saved);
          setJustSaved(true);
        },
      },
    );
  };

  const placed = save.error instanceof ApiProblem ? save.error.problems : [];
  const rowProblems = group(
    placed.flatMap((p) => (p.row == null ? [] : [[p.row, p.detail] as const])),
  );
  const parameterProblems = group(
    placed.flatMap((p) => (p.parameter == null ? [] : [[p.parameter, p.detail] as const])),
  );
  const { content } = draft;
  const systems = SYSTEMS_OF[kind];

  const settings = (
    <Stack gap="md" maw="72rem">
      {save.error !== null && <ErrorAlert>{save.error.message}</ErrorAlert>}
      {newer && dirty && (
        <ErrorAlert color="yellow">
          {task.saved_by ?? "Someone"} saved version {task.version} since you began. Yours becomes
          the newest if you save; the other stays under Versions.
        </ErrorAlert>
      )}
      <Paper withBorder p="md">
        <Stack gap="sm">
          <TextInput
            label="Name"
            maxLength={100}
            readOnly={!canManage}
            value={draft.name}
            onChange={(e) => {
              set({ name: e.currentTarget.value });
            }}
          />
          <Textarea
            label="Description"
            autosize
            maxLength={500}
            readOnly={!canManage}
            value={draft.description}
            onChange={(e) => {
              set({ description: e.currentTarget.value });
            }}
          />
          <Group gap="xl" align="flex-start">
            {systems.length === 1 ? (
              <Stack gap={4}>
                <Text size="sm" fw={500}>
                  Systems
                </Text>
                <Text size="sm">{systemsText(systems)}</Text>
              </Stack>
            ) : (
              <Checkbox.Group
                label="Systems"
                value={draft.systems}
                onChange={(chosen) => {
                  set({ systems: systems.filter((s) => chosen.includes(s)) });
                }}
              >
                <Group gap="lg" mt="xs">
                  {systems.map((s) => (
                    <Checkbox key={s} value={s} label={SYSTEM[s]} disabled={!canManage} />
                  ))}
                </Group>
              </Checkbox.Group>
            )}
            <DurationInput
              label="Timeout"
              description="Then the task is stopped. At most 24 hours."
              disabled={!canManage}
              value={draft.timeout_seconds === 0 ? null : draft.timeout_seconds}
              onChange={(seconds) => {
                set({ timeout_seconds: seconds ?? 0 });
              }}
            />
          </Group>
        </Stack>
      </Paper>
      {content.kind === "editor" ? (
        <>
          <ParametersPanel
            parameters={content.document.parameters}
            readOnly={!canManage}
            problems={parameterProblems}
            onChange={(parameters) => {
              set({ content: { ...content, document: { ...content.document, parameters } } });
            }}
          />
          <Paper withBorder p="md" component="section" aria-label="Script Editor">
            <Stack gap="sm">
              <Title order={2} size="h4">
                Rows
              </Title>
              <RowList
                rows={content.document.rows}
                variables={variablesOf(content.document)}
                readOnly={!canManage}
                problems={rowProblems}
                onChange={(rows) => {
                  set({ content: { ...content, document: { ...content.document, rows } } });
                }}
              />
            </Stack>
          </Paper>
        </>
      ) : (
        <CodeEditor
          label="Script"
          readOnly={!canManage}
          lines={24}
          value={content.script}
          onChange={(script) => {
            set({ content: { ...content, script } });
          }}
        />
      )}
      {canManage && (
        <Group gap="sm">
          <Button loading={save.isPending} disabled={!dirty} onClick={submit}>
            Save
          </Button>
          <Button
            variant="default"
            disabled={!dirty || save.isPending}
            onClick={() => {
              setBase(task);
              setDraft(task === null ? newTask(kind) : valuesOf(task));
              save.reset();
            }}
          >
            Cancel
          </Button>
          {justSaved && base !== null && (
            <Group gap={4} c="teal">
              <IconCheck size="1rem" aria-hidden />
              <Text size="sm">Saved as version {base.version}</Text>
            </Group>
          )}
        </Group>
      )}
    </Stack>
  );

  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Stack gap={0} miw={0}>
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {task === null ? `New ${KIND[kind]} Task` : task.name}
          </Title>
          {task !== null && (
            <Text size="sm" c="dimmed">
              {KIND[kind]}, version {task.version}
            </Text>
          )}
        </Stack>
        {task !== null && (
          <Group gap="sm">
            {canRun && (
              <Button
                leftSection={<IconPlayerPlay aria-hidden size="1rem" />}
                // What runs is what is saved.
                disabled={dirty}
                title={dirty ? "Save first" : undefined}
                onClick={() => {
                  setRunning(true);
                }}
              >
                Run
              </Button>
            )}
            {canManage && (
              <Button
                variant="default"
                leftSection={<IconTrash aria-hidden size="1rem" />}
                onClick={() => {
                  setDeleting(true);
                }}
              >
                Delete
              </Button>
            )}
          </Group>
        )}
      </Group>
      {task === null ? (
        settings
      ) : (
        <Tabs defaultValue="task" keepMounted={false}>
          <Tabs.List>
            <Tabs.Tab value="task">Task</Tabs.Tab>
            <Tabs.Tab value="versions">Versions</Tabs.Tab>
            <Tabs.Tab value="runs">Runs</Tabs.Tab>
          </Tabs.List>
          <Tabs.Panel value="task" pt="md">
            {settings}
          </Tabs.Panel>
          <Tabs.Panel value="versions" pt="md">
            <VersionsTab task={task} canRestore={canManage} onRestored={take} />
          </Tabs.Panel>
          <Tabs.Panel value="runs" pt="md">
            <RunsTab task={task.id} />
          </Tabs.Panel>
        </Tabs>
      )}
      <RunModal
        opened={running}
        task={task?.id}
        onClose={() => {
          setRunning(false);
        }}
      />
      <Modal
        opened={deleting}
        onClose={() => {
          setDeleting(false);
        }}
        title="Delete Task"
        centered
      >
        {deleting && task !== null && (
          <DeleteTask
            task={task}
            onClose={() => {
              setDeleting(false);
            }}
            onDeleted={() => {
              leaving.current = true;
              void navigate({ to: "/tasks" });
            }}
          />
        )}
      </Modal>
      <Modal
        opened={blocker.status === "blocked"}
        onClose={() => {
          blocker.reset?.();
        }}
        title="Leave Without Saving"
        centered
      >
        <Stack gap="md">
          <Text size="sm">What you changed on this task is not saved.</Text>
          <Group justify="flex-end" gap="sm">
            <Button
              variant="default"
              data-autofocus
              onClick={() => {
                blocker.reset?.();
              }}
            >
              Stay
            </Button>
            <Button
              color="red.8"
              onClick={() => {
                blocker.proceed?.();
              }}
            >
              Leave
            </Button>
          </Group>
        </Stack>
      </Modal>
    </Stack>
  );
}

/** Where a task ran. */
function RunsTab({ task }: { task: string }) {
  useDeviceEvents();
  const [page, setPage] = useState(1);
  return (
    <JobList
      id="task-runs"
      showTask={false}
      filter={{ task_id: task }}
      page={page}
      onPage={setPage}
      none="It has not run yet."
    />
  );
}
