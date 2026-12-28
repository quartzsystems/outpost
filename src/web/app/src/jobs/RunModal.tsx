// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Modal, SegmentedControl, Select, Stack, Text, TextInput } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { ErrorAlert } from "../components/States";
import type { DeviceView } from "../devices/queries";
import { useSaveScheduledTask } from "../schedules/queries";
import { ScheduleFields } from "../schedules/ScheduleFields";
import { newWhen, scheduleOf } from "../schedules/when";
import { ownTimeZone, scheduleText } from "../schedules/words";
import { taskQueryOptions, tasksQueryOptions } from "../tasks/queries";
import { KIND } from "../tasks/words";
import {
  ParameterFields,
  parameterInputs,
  parameterProblem,
  parametersOf,
  type ParameterValues,
} from "./ParameterFields";
import { useRunTask } from "./queries";
import { Summary } from "./Summary";
import { NO_TARGET, targetOf } from "./target";
import { TargetFields } from "./TargetFields";
import { WaitSelect } from "./WaitSelect";
import { devicesText } from "./words";

interface Props {
  opened: boolean;
  onClose: () => void;
  /** The task to run, by id; without one it is chosen here. */
  task?: string;
  /** The devices to run it on; without them they are chosen here. */
  devices?: readonly DeviceView[];
  /** Starts with Schedule rather than Run Now. */
  schedule?: boolean;
}

/** Runs a task on devices, now or by a schedule. */
export function RunModal({ opened, onClose, ...rest }: Props) {
  return (
    <Modal
      opened={opened}
      onClose={onClose}
      title={rest.schedule === true ? "Schedule Task" : "Run Task"}
      size="46rem"
      centered
      closeOnClickOutside={false}
    >
      {opened && <Run onClose={onClose} {...rest} />}
    </Modal>
  );
}

const DAY = 86_400;

function Run({ onClose, task: given, devices, schedule = false }: Omit<Props, "opened">) {
  const navigate = useNavigate();
  const run = useRunTask();
  const save = useSaveScheduledTask();
  const [taskId, setTaskId] = useState<string | null>(given ?? null);
  const [values, setValues] = useState<ParameterValues>({});
  const [chosen, setChosen] = useState(NO_TARGET);
  const [later, setLater] = useState(schedule);
  const [when, setWhen] = useState(() => newWhen(ownTimeZone()));
  const [name, setName] = useState("");
  const [wait, setWait] = useState<number | null>(DAY);
  const [tried, setTried] = useState(false);

  const tasks = useQuery({ ...tasksQueryOptions, enabled: given === undefined });
  const task = useQuery({ ...taskQueryOptions(taskId ?? ""), enabled: taskId !== null });
  const parameters = parametersOf(task.data?.content);
  const target =
    devices === undefined
      ? targetOf(chosen)
      : ({ kind: "devices", device_ids: devices.map((d) => d.id) } as const);
  const due = scheduleOf(when);
  const problem =
    taskId === null
      ? "Choose a task."
      : target === null
        ? "Choose where it runs."
        : later && typeof due === "string"
          ? due
          : parameters.some((p) => parameterProblem(p, values, false) !== null)
            ? "Fill in the parameters."
            : null;

  const submit = () => {
    setTried(true);
    if (problem !== null || taskId === null || target === null || task.data === undefined) return;
    const what = {
      task_id: taskId,
      target,
      parameters: parameterInputs(parameters, values, false),
      wait_seconds: wait,
    };
    if (!later) {
      run.mutate(what, {
        onSuccess: (job) => {
          onClose();
          void navigate({
            to: "/task-history/$shortId",
            params: { shortId: String(job.short_id) },
          });
        },
      });
      return;
    }
    if (typeof due === "string") return;
    const body = {
      ...what,
      name: name.trim() === "" ? null : name.trim(),
      schedule: due,
      time_zone: when.zone,
    };
    save.mutate(
      { id: null, body },
      {
        onSuccess: (entry) => {
          onClose();
          void navigate({
            to: "/scheduled-tasks/$shortId",
            params: { shortId: String(entry.short_id) },
          });
        },
      },
    );
  };

  const error = (later ? save.error : run.error) ?? tasks.error ?? task.error;
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        e.stopPropagation();
        submit();
      }}
    >
      <Stack gap="md">
        {error !== null && <ErrorAlert>{error.message}</ErrorAlert>}
        {given === undefined ? (
          <Select
            label="Task"
            placeholder="Choose a task"
            searchable
            allowDeselect={false}
            data-autofocus
            nothingFoundMessage="No tasks found"
            data={(tasks.data ?? []).map((t) => ({
              value: t.id,
              label: `${t.name} (${KIND[t.kind]})`,
            }))}
            value={taskId}
            onChange={(id) => {
              setTaskId(id);
              setValues({});
            }}
          />
        ) : (
          <Text size="sm">
            Task <strong>{task.data?.name}</strong>
          </Text>
        )}
        {devices === undefined ? (
          <TargetFields value={chosen} onChange={setChosen} />
        ) : (
          <Text size="sm">
            On{" "}
            {devices.length === 1 ? (
              <strong>{devices[0]?.name}</strong>
            ) : (
              `the ${devicesText(devices.length)} selected`
            )}
            .
          </Text>
        )}
        {parameters.length > 0 && (
          <ParameterFields
            parameters={parameters}
            values={values}
            onChange={setValues}
            showProblems={tried}
          />
        )}
        <SegmentedControl
          aria-label="When to run"
          w="fit-content"
          data={[
            { value: "now", label: "Run Now" },
            { value: "later", label: "Schedule" },
          ]}
          value={later ? "later" : "now"}
          onChange={(v) => {
            setLater(v === "later");
          }}
        />
        {later && (
          <>
            <TextInput
              label="Name"
              placeholder={task.data?.name}
              description="The task's own if left empty."
              maxLength={100}
              value={name}
              onChange={(e) => {
                setName(e.currentTarget.value);
              }}
            />
            <ScheduleFields value={when} onChange={setWhen} />
          </>
        )}
        <WaitSelect value={wait} onChange={setWait} />
        <Summary
          task={taskId}
          systems={task.data?.systems ?? []}
          target={target}
          waits={wait !== null}
        />
        {later && typeof due !== "string" && (
          <Text size="sm" c="dimmed">
            {scheduleText(due, when.zone)}. Devices are looked up each time.
          </Text>
        )}
        {tried && problem !== null && (
          <Text size="sm" c="var(--mantine-color-error)" role="alert">
            {problem}
          </Text>
        )}
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" loading={run.isPending || save.isPending}>
            {later ? "Schedule" : "Run Now"}
          </Button>
        </Group>
      </Stack>
    </form>
  );
}
