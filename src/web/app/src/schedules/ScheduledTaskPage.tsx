// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Group,
  Modal,
  Paper,
  Select,
  Stack,
  Switch,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { IconCheck, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable } from "../components/DataTable";
import { ErrorAlert, Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { dateTime } from "../devices/words";
import {
  ParameterFields,
  parameterInputs,
  parameterProblem,
  parametersOf,
  type ParameterValues,
} from "../jobs/ParameterFields";
import { Summary } from "../jobs/Summary";
import { targetOf, targetValue } from "../jobs/target";
import { TargetFields } from "../jobs/TargetFields";
import { WaitSelect } from "../jobs/WaitSelect";
import {
  taskQueryOptions,
  tasksQueryOptions,
  taskVersionQueryOptions,
  taskVersionsQueryOptions,
} from "../tasks/queries";
import { useCurrentEntry } from "./currentEntry";
import { LastResult } from "./LastResult";
import {
  firingsQueryOptions,
  useDeleteScheduledTask,
  usePauseScheduledTask,
  useSaveScheduledTask,
  type ScheduledTask,
} from "./queries";
import { ScheduleFields } from "./ScheduleFields";
import { scheduleOf, whenOf } from "./when";
import { scheduleText } from "./words";

/** One scheduled task: what it does and when, and each time it did. */
export function ScheduledTaskPage() {
  const { data: entry, error } = useCurrentEntry();
  usePageTitle(entry?.name ?? "Scheduled Task");
  if (entry === undefined) return <Pending what="The scheduled task" error={error} />;
  return <Entry key={entry.id} entry={entry} />;
}

function Entry({ entry }: { entry: ScheduledTask }) {
  const canRun = useCan("scripts.run");
  const pause = usePauseScheduledTask();
  const [deleting, setDeleting] = useState(false);
  const finished = entry.finished_at !== null;
  return (
    <Stack gap="lg">
      <Group justify="space-between">
        <Stack gap={0} miw={0}>
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {entry.name}
          </Title>
          <Text size="sm" c="dimmed">
            {scheduleText(entry.schedule, entry.time_zone)}.{" "}
            {finished
              ? `Finished ${dateTime(entry.finished_at) ?? ""}.`
              : entry.paused
                ? "Paused."
                : `Next ${dateTime(entry.next_at) ?? "never"}.`}
          </Text>
        </Stack>
        {canRun && (
          <Group gap="md">
            {!finished && (
              <Switch
                label="Active"
                disabled={pause.isPending}
                checked={!entry.paused}
                onChange={(e) => {
                  pause.mutate({ id: entry.id, paused: !e.currentTarget.checked });
                }}
              />
            )}
            <Button
              variant="default"
              leftSection={<IconTrash aria-hidden size="1rem" />}
              onClick={() => {
                setDeleting(true);
              }}
            >
              Delete
            </Button>
          </Group>
        )}
      </Group>
      {pause.isError && <ErrorAlert>{pause.error.message}</ErrorAlert>}
      {entry.paused && entry.pause_reason !== null && (
        <ErrorAlert color="yellow">It paused itself: {entry.pause_reason}</ErrorAlert>
      )}
      <EntryForm key={entry.updated_at} entry={entry} canEdit={canRun} />
      <Firings entry={entry} />
      <Modal
        opened={deleting}
        onClose={() => {
          setDeleting(false);
        }}
        title="Delete Scheduled Task"
        centered
      >
        {deleting && (
          <DeleteEntry
            entry={entry}
            onClose={() => {
              setDeleting(false);
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}

const LATEST = "latest";

function EntryForm({ entry, canEdit }: { entry: ScheduledTask; canEdit: boolean }) {
  const save = useSaveScheduledTask();
  const [name, setName] = useState(entry.name);
  const [taskId, setTaskId] = useState(entry.task_id);
  const [version, setVersion] = useState(entry.version);
  const [target, setTarget] = useState(() => targetValue(entry.target));
  const [when, setWhen] = useState(() => whenOf(entry.schedule, entry.time_zone));
  const [wait, setWait] = useState(entry.wait_seconds);
  const [values, setValues] = useState<ParameterValues>(() =>
    Object.fromEntries(entry.parameters.flatMap((p) => (p.value === null ? [] : [[p.name, p.value]]))),
  );
  const [changed, setChanged] = useState(false);
  const [tried, setTried] = useState(false);

  const tasks = useQuery(tasksQueryOptions);
  const versions = useQuery(taskVersionsQueryOptions(taskId));
  const latest = useQuery({ ...taskQueryOptions(taskId), enabled: version === null });
  const pinned = useQuery({
    ...taskVersionQueryOptions(taskId, version ?? 0),
    enabled: version !== null,
  });
  const task = version === null ? latest : pinned;
  const parameters = parametersOf(task.data?.content);
  // A secret it holds stays as it was when nothing new is entered.
  const holds = new Set(
    taskId === entry.task_id ? entry.parameters.filter((p) => p.secret).map((p) => p.name) : [],
  );
  const kept = parameters.filter((p) => p.secret).every((p) => holds.has(p.name));
  const chosen = targetOf(target);
  const due = scheduleOf(when);
  const problem =
    chosen === null
      ? "Choose where it runs."
      : typeof due === "string"
        ? due
        : parameters.some((p) => parameterProblem(p, values, kept) !== null)
          ? "Fill in the parameters."
          : null;

  /** Marks the form as changed along with a field. */
  const edit =
    <T,>(set: (value: T) => void) =>
    (value: T) => {
      set(value);
      setChanged(true);
    };

  const submit = () => {
    setTried(true);
    if (problem !== null || chosen === null || typeof due === "string" || task.data === undefined) {
      return;
    }
    save.mutate(
      {
        id: entry.id,
        body: {
          name: name.trim() === "" ? null : name.trim(),
          task_id: taskId,
          version,
          target: chosen,
          parameters: parameterInputs(parameters, values, kept),
          schedule: due,
          time_zone: when.zone,
          wait_seconds: wait,
        },
      },
      {
        onSuccess: () => {
          setChanged(false);
        },
      },
    );
  };

  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <Paper withBorder p="md" maw="60rem">
        <Stack gap="md">
          {save.isError && <ErrorAlert>{save.error.message}</ErrorAlert>}
          {task.isError && <ErrorAlert>{task.error.message}</ErrorAlert>}
          <TextInput
            label="Name"
            description="The task's own if left empty."
            maxLength={100}
            readOnly={!canEdit}
            value={name}
            onChange={(e) => {
              edit(setName)(e.currentTarget.value);
            }}
          />
          <Group gap="sm" grow>
            <Select
              label="Task"
              searchable
              allowDeselect={false}
              disabled={!canEdit}
              data={(tasks.data ?? [{ id: entry.task_id, name: entry.task_name }]).map((t) => ({
                value: t.id,
                label: t.name,
              }))}
              value={taskId}
              onChange={(id) => {
                if (id === null || id === taskId) return;
                edit(setTaskId)(id);
                setVersion(null);
                setValues({});
              }}
            />
            <Select
              label="Version"
              allowDeselect={false}
              disabled={!canEdit}
              data={[
                { value: LATEST, label: "Always the latest" },
                ...(versions.data ?? []).map((v) => ({
                  value: String(v.version),
                  label: `Version ${String(v.version)}`,
                })),
              ]}
              value={version === null ? LATEST : String(version)}
              onChange={(v) => {
                edit(setVersion)(v === null || v === LATEST ? null : Number(v));
              }}
            />
          </Group>
          {parameters.length > 0 && (
            <ParameterFields
              parameters={parameters}
              values={values}
              onChange={edit(setValues)}
              showProblems={tried}
              kept={kept}
              disabled={!canEdit}
            />
          )}
          <TargetFields value={target} onChange={edit(setTarget)} disabled={!canEdit} />
          <ScheduleFields value={when} onChange={edit(setWhen)} disabled={!canEdit} />
          <WaitSelect value={wait} onChange={edit(setWait)} disabled={!canEdit} />
          {canEdit && (
            <Summary
              task={taskId}
              systems={task.data?.systems ?? []}
              target={chosen}
              waits={wait !== null}
            />
          )}
          <Text size="sm" c="dimmed">
            Saved by {entry.saved_by.name} on {dateTime(entry.updated_at)}: it runs with their
            permissions. Whoever saves or resumes it takes that over.
          </Text>
          {tried && problem !== null && (
            <Text size="sm" c="var(--mantine-color-error)" role="alert">
              {problem}
            </Text>
          )}
          {canEdit && (
            <Group gap="sm">
              <Button type="submit" loading={save.isPending} disabled={!changed}>
                {entry.finished_at === null ? "Save" : "Save and Schedule Again"}
              </Button>
              {save.isSuccess && !changed && (
                <Group gap={4} c="teal">
                  <IconCheck size="1rem" aria-hidden />
                  <Text size="sm">Saved</Text>
                </Group>
              )}
            </Group>
          )}
        </Stack>
      </Paper>
    </form>
  );
}

/** Each time it came due, and what came of it. */
function Firings({ entry }: { entry: ScheduledTask }) {
  const firings = useQuery({ ...firingsQueryOptions(entry.id), refetchInterval: 30_000 });
  return (
    <Stack gap="sm" component="section" aria-label="History">
      <Title order={2} size="h4">
        History
      </Title>
      {firings.data === undefined ? (
        <Pending what="The history" error={firings.error} />
      ) : firings.data.length === 0 ? (
        <Text size="sm" c="dimmed">
          It has not come due yet.
        </Text>
      ) : (
        <DataTable
          id="scheduled-task-firings"
          label="History"
          rows={firings.data}
          rowKey={(f) => f.id}
          columns={[
            { key: "due", header: "Due", width: "14rem", render: (f) => dateTime(f.due_at) },
            { key: "fired", header: "Started", width: "14rem", render: (f) => dateTime(f.fired_at) },
            {
              key: "result",
              header: "Result",
              render: (f) =>
                f.job === null ? (
                  <Text size="sm">Skipped: {f.reason}</Text>
                ) : (
                  <LastResult job={f.job} />
                ),
            },
          ]}
        />
      )}
    </Stack>
  );
}

function DeleteEntry({ entry, onClose }: { entry: ScheduledTask; onClose: () => void }) {
  const remove = useDeleteScheduledTask();
  const navigate = useNavigate();
  return (
    <Stack gap="md">
      {remove.isError && <ErrorAlert>{remove.error.message}</ErrorAlert>}
      <Text size="sm">
        Delete <strong>{entry.name}</strong>? It will not run again. What it did stays in Task
        History.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(entry.id, {
              onSuccess: () => {
                void navigate({ to: "/scheduled-tasks" });
              },
            });
          }}
        >
          Delete
        </Button>
      </Group>
    </Stack>
  );
}
