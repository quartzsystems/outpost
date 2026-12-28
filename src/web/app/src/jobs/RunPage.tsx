// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Button, CopyButton, Group, Paper, Stack, Text, Title } from "@mantine/core";
import { IconCheck, IconCopy, IconDownload, IconPlayerStop } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useCan } from "../auth/guards";
import { ErrorAlert, Pending } from "../components/States";
import { useNow } from "../components/useNow";
import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { dateTime } from "../devices/words";
import { useCurrentJob, useCurrentRun } from "./currentJob";
import { outputQueryOptions, outputText, sizeText, useWatchRun, type Output } from "./output";
import { OutputView } from "./OutputView";
import { isOver, useCancelRun, type RunView } from "./queries";
import { RowResults, useRowWords } from "./RowResults";
import { StatusBadge } from "./StatusBadge";
import { tookText } from "./words";

/** One run: what it printed, as it does. */
export function RunPage() {
  const started = useDeviceEvents();
  const { data: run, error } = useCurrentRun();
  usePageTitle(run === undefined ? "Output" : `${run.task_name} on ${run.device_name}`);
  if (run === undefined) return <Pending what="This run" error={error} />;
  return <Run key={run.id} run={run} started={started} />;
}

function download(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  URL.revokeObjectURL(url);
}

/** A name every system takes. */
const fileName = (run: RunView) =>
  `${run.task_name} on ${run.device_name}.txt`.replace(/[\\/:*?"<>|]/g, "-");

function Run({ run, started }: { run: RunView; started: number }) {
  const over = isOver(run.status);
  const canRun = useCan("scripts.run");
  const cancel = useCancelRun();
  const job = useCurrentJob();
  const editor = run.kind === "editor";
  const words = useRowWords(
    run.task_id,
    job.data?.version ?? 0,
    editor && job.data !== undefined,
  );
  const now = useNow(!over && run.started_at !== null);
  useWatchRun(run.id, started, !over);
  const output = useQuery(outputQueryOptions(run.id));

  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Group gap="sm" miw={0}>
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {run.task_name}
          </Title>
          <StatusBadge status={run.status} />
        </Group>
        {canRun && !over && (
          <Button
            variant="default"
            leftSection={<IconPlayerStop aria-hidden size="1rem" />}
            loading={cancel.isPending}
            disabled={run.cancel_requested}
            onClick={() => {
              cancel.mutate(run.id);
            }}
          >
            {run.cancel_requested ? "Stopping…" : "Cancel"}
          </Button>
        )}
      </Group>
      {cancel.isError && <ErrorAlert>{cancel.error.message}</ErrorAlert>}
      <Text size="sm" c="dimmed">
        On{" "}
        <Anchor
          size="sm"
          renderRoot={(props) => (
            <Link
              to="/devices/$shortId"
              params={{ shortId: String(run.device_short_id) }}
              {...props}
            />
          )}
        >
          {run.device_name}
        </Anchor>
        {[
          ...(run.started_at === null ? [] : [`started ${dateTime(run.started_at) ?? ""}`]),
          ...(run.started_at === null
            ? []
            : [`${over ? "took" : "running for"} ${tookText(run.started_at, run.finished_at, now) ?? ""}`]),
          ...(run.exit_code === null ? [] : [`exit code ${String(run.exit_code)}`]),
        ]
          .map((s) => `, ${s}`)
          .join("")}
      </Text>
      {run.reason !== "" && <Text size="sm">{run.reason}</Text>}
      {editor && run.rows.length > 0 && (
        <Paper withBorder p="md" component="section" aria-label="Rows">
          <RowResults rows={run.rows} words={words} />
        </Paper>
      )}
      {output.data === undefined ? (
        <Pending what="The output" error={output.error} />
      ) : (
        <OutputSection run={run} output={output.data} words={editor ? words : null} />
      )}
    </Stack>
  );
}

function OutputSection({
  run,
  output,
  words,
}: {
  run: RunView;
  output: Output;
  words: ReturnType<typeof useRowWords> | null;
}) {
  if (output.removed) {
    return (
      <Text size="sm" c="dimmed">
        The output was kept as long as the settings say, and has been deleted.
      </Text>
    );
  }
  const empty = output.pieces.length === 0;
  if (empty && isOver(run.status)) {
    return (
      <Text size="sm" c="dimmed">
        It printed nothing.
      </Text>
    );
  }
  return (
    <Stack gap="xs">
      <Group justify="space-between">
        <Group gap="sm">
          <Title order={2} size="h4">
            Output
          </Title>
          <Text size="sm" c="dimmed">
            {sizeText(output.bytes)}
          </Text>
        </Group>
        <Group gap="xs">
          <CopyButton value={empty ? "" : outputText(output)}>
            {({ copied, copy }) => (
              <Button
                variant="default"
                size="xs"
                disabled={empty}
                leftSection={
                  copied ? <IconCheck aria-hidden size="1rem" /> : <IconCopy aria-hidden size="1rem" />
                }
                onClick={copy}
              >
                {copied ? "Copied" : "Copy"}
              </Button>
            )}
          </CopyButton>
          <Button
            variant="default"
            size="xs"
            disabled={empty}
            leftSection={<IconDownload aria-hidden size="1rem" />}
            onClick={() => {
              download(fileName(run), outputText(output));
            }}
          >
            Download
          </Button>
        </Group>
      </Group>
      <OutputView output={output} rows={words} />
    </Stack>
  );
}
