// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Code, Modal, Stack, Text, Title } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useInfiniteQuery } from "@tanstack/react-query";
import { useState } from "react";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import { bytes } from "../devices/units";
import { dateTime } from "../devices/words";
import {
  remoteFilesQueryOptions,
  type RemoteFile,
  type RemoteSessionEvent,
  type RemoteTransfer,
} from "./queries";
import { endedText } from "./words";

interface Row extends RemoteTransfer {
  id: number;
  at: string;
}

const FILES: Column<RemoteFile>[] = [
  { key: "path", header: "On the device", render: (f) => f.path },
  { key: "size", header: "Size", width: "7rem", render: (f) => bytes(f.size) },
  {
    key: "sha256",
    header: "SHA-256",
    width: "14rem",
    render: (f) => <Code title={f.sha256}>{f.sha256.slice(0, 16)}</Code>,
  },
];

function Files({ session, transfer }: { session: string; transfer: Row }) {
  const { data, error, hasNextPage, isFetchingNextPage, fetchNextPage } = useInfiniteQuery(
    remoteFilesQueryOptions(session, transfer.id),
  );
  if (data === undefined) return <Pending what="The list" error={error} />;
  const files = data.pages.flatMap((page) => page.items);
  return (
    <Stack gap="md">
      {files.length === 0 ? (
        <Text size="sm" c="dimmed">
          No file arrived whole.
        </Text>
      ) : (
        <DataTable
          id="remote-files"
          label="Files"
          columns={FILES}
          rows={files}
          rowKey={(f) => `${f.path} ${f.at}`}
          minWidth="40rem"
        />
      )}
      {error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {error.message}
        </Alert>
      )}
      {hasNextPage && (
        <Button
          variant="default"
          loading={isFetchingNextPage}
          onClick={() => {
            void fetchNextPage();
          }}
        >
          Show More
        </Button>
      )}
    </Stack>
  );
}

/** The files that went from one side of a session to the other. */
export function RemoteTransfers({
  session,
  events,
}: {
  session: string;
  events: RemoteSessionEvent[];
}) {
  const [shown, setShown] = useState<Row | null>(null);
  const rows = events.flatMap(({ id, at, transfer }) =>
    transfer === null ? [] : [{ id, at, ...transfer }],
  );
  if (rows.length === 0) return null;
  const columns: Column<Row>[] = [
    { key: "at", header: "Time", width: "14rem", render: (t) => dateTime(t.at) },
    {
      key: "way",
      header: "Direction",
      width: "10rem",
      render: (t) => (t.to_device ? "To the device" : "From the device"),
    },
    { key: "folder", header: "Folder on the device", render: (t) => t.folder },
    {
      key: "files",
      header: "Files",
      width: "10rem",
      render: (t) =>
        t.failed === 0
          ? t.files.toLocaleString()
          : `${t.files.toLocaleString()}, ${t.failed.toLocaleString()} failed`,
    },
    { key: "size", header: "Size", width: "7rem", render: (t) => bytes(t.bytes) },
    { key: "ended", header: "Ended", width: "10rem", render: (t) => endedText(t.ended) },
    {
      key: "show",
      header: "",
      width: "8rem",
      render: (t) => (
        <Button
          variant="default"
          size="compact-sm"
          onClick={() => {
            setShown(t);
          }}
        >
          Show Files
        </Button>
      ),
    },
  ];
  return (
    <Stack gap="xs" component="section" aria-label="File Transfer">
      <Title order={2} size="h4">
        File Transfer
      </Title>
      <DataTable
        id="remote-transfers"
        label="File Transfer"
        columns={columns}
        rows={rows}
        rowKey={(t) => String(t.id)}
        minWidth="60rem"
      />
      <Modal
        opened={shown !== null}
        onClose={() => {
          setShown(null);
        }}
        title="Files"
        size="xl"
        centered
      >
        {shown !== null && <Files session={session} transfer={shown} />}
      </Modal>
    </Stack>
  );
}
