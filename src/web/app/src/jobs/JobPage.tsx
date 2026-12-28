// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Anchor,
  Badge,
  Button,
  Group,
  Modal,
  Pagination,
  Stack,
  Text,
  Title,
} from "@mantine/core";
import {
  IconChevronDown,
  IconChevronRight,
  IconPlayerStop,
  IconRefresh,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { ErrorAlert, Pending } from "../components/States";
import { useNow } from "../components/useNow";
import { usePageTitle } from "../components/usePageTitle";
import { Facts } from "../devices/Facts";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { dateTime } from "../devices/words";
import { taskVersionQueryOptions } from "../tasks/queries";
import { KIND } from "../tasks/words";
import { useCurrentJob } from "./currentJob";
import { CountsBar, StartedBy } from "./JobsTable";
import {
  ParameterFields,
  parameterProblem,
  parametersOf,
  type ParameterValues,
} from "./ParameterFields";
import {
  failed,
  isOver,
  jobRunsQueryOptions,
  runQueryOptions,
  total,
  useCancelJob,
  useRunAgain,
  type JobView,
  type RunStatus,
  type RunView,
} from "./queries";
import { RowResults, useRowWords, type RowWords } from "./RowResults";
import { StatusBadge } from "./StatusBadge";
import { WaitSelect } from "./WaitSelect";
import { parameterText, STATUS, STATUS_COLOR, STATUSES, targetText, tookText } from "./words";

/** One job: what ran, where, and how it went. */
export function JobPage() {
  useDeviceEvents();
  const { data: job, error } = useCurrentJob();
  usePageTitle(job?.task_name ?? "Task");
  if (job === undefined) return <Pending what="This entry" error={error} />;
  return <Job key={job.id} job={job} />;
}

function Job({ job }: { job: JobView }) {
  const canRun = useCan("scripts.run");
  const cancel = useCancelJob();
  const [again, setAgain] = useState(false);
  const [status, setStatus] = useState<RunStatus | null>(null);
  const now = useNow(job.finished_at === null);
  return (
    <Stack gap="lg">
      <Group justify="space-between">
        <Title order={1} style={{ overflowWrap: "anywhere" }}>
          {job.task_name}
        </Title>
        {canRun && (
          <Group gap="sm">
            {job.finished_at === null && (
              <Button
                variant="default"
                leftSection={<IconPlayerStop aria-hidden size="1rem" />}
                loading={cancel.isPending}
                onClick={() => {
                  cancel.mutate(job.id);
                }}
              >
                Cancel
              </Button>
            )}
            {failed(job.counts) > 0 && !job.task_deleted && (
              <Button
                variant="default"
                leftSection={<IconRefresh aria-hidden size="1rem" />}
                onClick={() => {
                  setAgain(true);
                }}
              >
                Run Again on Failed
              </Button>
            )}
          </Group>
        )}
      </Group>
      {cancel.isError && <ErrorAlert>{cancel.error.message}</ErrorAlert>}
      <Facts
        title="About"
        rows={[
          [
            "Task",
            <Text key="task" size="sm">
              {job.task_deleted ? (
                `${job.task_name} (deleted)`
              ) : (
                <Anchor
                  size="sm"
                  renderRoot={(props) => (
                    <Link
                      to="/tasks/$shortId"
                      params={{ shortId: String(job.task_short_id) }}
                      {...props}
                    />
                  )}
                >
                  {job.task_name}
                </Anchor>
              )}
              , {KIND[job.kind]}, version {job.version}
            </Text>,
          ],
          ["Started by", <StartedBy key="by" job={job} />],
          ["Started", dateTime(job.created_at)],
          ["Targets", targetText(job, total(job.counts))],
          [
            "Parameters",
            job.parameters.length === 0 ? null : (
              <Stack key="parameters" gap={0}>
                {job.parameters.map((p) => (
                  <Text key={p.name} size="sm" style={{ overflowWrap: "anywhere" }}>
                    {parameterText(p)}
                  </Text>
                ))}
              </Stack>
            ),
          ],
          [
            "Finished",
            job.finished_at === null
              ? `Not yet. Offline devices have until ${dateTime(job.expires_at) ?? ""}.`
              : dateTime(job.finished_at),
          ],
          ["Duration", tookText(job.created_at, job.finished_at, now)],
        ]}
      />
      <Stack gap="xs">
        <CountsBar counts={job.counts} />
        <Group gap="xs" role="group" aria-label="Show only">
          {STATUSES.filter((s) => job.counts[s] > 0 || s === status).map((s) => (
            <Badge
              key={s}
              component="button"
              type="button"
              variant={status === s ? "filled" : "light"}
              color={STATUS_COLOR[s]}
              aria-pressed={status === s}
              style={{ cursor: "pointer" }}
              onClick={() => {
                setStatus(status === s ? null : s);
              }}
            >
              {STATUS[s]} {job.counts[s]}
            </Badge>
          ))}
        </Group>
      </Stack>
      <Runs key={status ?? ""} job={job} status={status} />
      <Modal
        opened={again}
        onClose={() => {
          setAgain(false);
        }}
        title="Run Again on Failed"
        centered
      >
        {again && (
          <RunAgain
            job={job}
            onClose={() => {
              setAgain(false);
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}

const PAGE_SIZE = 100;

function Runs({ job, status }: { job: JobView; status: RunStatus | null }) {
  const runs = useQuery(jobRunsQueryOptions(job.id));
  const [page, setPage] = useState(1);
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const editor = job.kind === "editor";
  const words = useRowWords(job.task_id, job.version, editor);
  const now = useNow(job.counts.running > 0);
  if (runs.data === undefined) return <Pending what="The list of devices" error={runs.error} />;
  const shown = status === null ? runs.data : runs.data.filter((r) => r.status === status);
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_SIZE));

  const columns: Column<RunView>[] = [
    ...(editor
      ? [
          {
            key: "open",
            header: "Rows",
            headerContent: "",
            width: "3rem",
            resizable: false,
            render: (r: RunView) => {
              const isOpen = open.has(r.id);
              const Icon = isOpen ? IconChevronDown : IconChevronRight;
              return (
                <ActionIcon
                  variant="subtle"
                  color="gray"
                  size="sm"
                  aria-expanded={isOpen}
                  aria-label={`Rows on ${r.device_name}`}
                  onClick={() => {
                    const next = new Set(open);
                    if (!next.delete(r.id)) next.add(r.id);
                    setOpen(next);
                  }}
                >
                  <Icon aria-hidden size="1rem" />
                </ActionIcon>
              );
            },
          },
        ]
      : []),
    {
      key: "device",
      header: "Device",
      sortValue: (r) => r.device_name,
      render: (r) => (
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          display="block"
          renderRoot={(props) => (
            <Link
              to="/devices/$shortId"
              params={{ shortId: String(r.device_short_id) }}
              {...props}
            />
          )}
        >
          {r.device_name}
        </Anchor>
      ),
    },
    {
      key: "company",
      header: "Company",
      sortValue: (r) => r.company_name,
      render: (r) => (
        <Text size="sm" truncate>
          {r.company_name}, {r.site_name}
        </Text>
      ),
    },
    {
      key: "status",
      header: "Status",
      sortValue: (r) => STATUS[r.status],
      render: (r) => <RunStatusCell run={r} />,
    },
    {
      key: "exit_code",
      header: "Exit Code",
      width: "7rem",
      sortValue: (r) => r.exit_code ?? -1,
      render: (r) => r.exit_code,
    },
    {
      key: "duration",
      header: "Duration",
      width: "8rem",
      render: (r) => tookText(r.started_at, r.finished_at, now),
    },
    {
      key: "output",
      header: "Output",
      width: "6rem",
      render: (r) => <OutputLink run={r} />,
    },
  ];
  return (
    <Stack gap="md">
      <DataTable
        id={editor ? "job-runs-rows" : "job-runs"}
        label="Devices"
        columns={columns}
        rows={shown.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE)}
        rowKey={(r) => r.id}
        minWidth="56rem"
        renderExpanded={(r) => (open.has(r.id) ? <Rows run={r} words={words} /> : null)}
      />
      {pages > 1 && (
        <Group justify="center">
          <Pagination total={pages} value={page} onChange={setPage} />
        </Group>
      )}
    </Stack>
  );
}

/** A run's status, and why it ended so. */
export function RunStatusCell({ run }: { run: RunView }) {
  return (
    <Group gap="xs" wrap="nowrap">
      <StatusBadge status={run.status} />
      <Text size="sm" c="dimmed" truncate title={run.reason}>
        {run.cancel_requested && !isOver(run.status) ? "Stopping…" : run.reason}
      </Text>
    </Group>
  );
}

export function OutputLink({ run }: { run: RunView }) {
  if (run.started_at === null) return null;
  return (
    <Anchor
      size="sm"
      aria-label={`Output of ${run.device_name}`}
      renderRoot={(props) => (
        <Link
          to="/task-history/$shortId/$runId"
          params={{ shortId: String(run.job_short_id), runId: run.id }}
          {...props}
        />
      )}
    >
      Output
    </Anchor>
  );
}

function Rows({ run, words }: { run: RunView; words: ReadonlyMap<string, RowWords> }) {
  const detail = useQuery(runQueryOptions(run.id));
  if (detail.data === undefined) return <Pending what="The run" error={detail.error} />;
  return <RowResults rows={detail.data.rows} words={words} />;
}

function RunAgain({ job, onClose }: { job: JobView; onClose: () => void }) {
  const navigate = useNavigate();
  const again = useRunAgain();
  const version = useQuery(taskVersionQueryOptions(job.task_id, job.version));
  const [values, setValues] = useState<ParameterValues>({});
  const [wait, setWait] = useState<number | null>(86_400);
  const [tried, setTried] = useState(false);
  // The others stay as they were; a secret is not kept once a job has ended.
  const secrets = parametersOf(version.data?.content).filter((p) => p.secret);
  const complete = secrets.every((p) => parameterProblem(p, values, false) === null);
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (!complete || version.data === undefined) return;
        const parameters = secrets
          .map((p) => ({ name: p.name, value: values[p.name] ?? "" }))
          .filter((p) => p.value !== "");
        again.mutate(
          { id: job.id, body: { parameters, wait_seconds: wait } },
          {
            onSuccess: (next) => {
              onClose();
              void navigate({
                to: "/task-history/$shortId",
                params: { shortId: String(next.short_id) },
              });
            },
          },
        );
      }}
    >
      <Stack gap="md">
        {again.isError && <ErrorAlert>{again.error.message}</ErrorAlert>}
        {version.isError && <ErrorAlert>{version.error.message}</ErrorAlert>}
        <Text size="sm">
          Runs version {job.version} again, with the same parameters, on the devices where it failed
          or timed out.
        </Text>
        {secrets.length > 0 && (
          <>
            <Text size="sm" c="dimmed">
              Secrets are not kept, so they are needed again.
            </Text>
            <ParameterFields
              parameters={secrets}
              values={values}
              onChange={setValues}
              showProblems={tried}
            />
          </>
        )}
        <WaitSelect value={wait} onChange={setWait} />
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" loading={again.isPending} disabled={version.data === undefined}>
            Run Again
          </Button>
        </Group>
      </Stack>
    </form>
  );
}
