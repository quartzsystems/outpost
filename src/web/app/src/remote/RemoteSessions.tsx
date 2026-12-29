// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Anchor, Button, Code, Stack, Text } from "@mantine/core";
import { IconAlertCircle, IconInfoCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import { useNow } from "../components/useNow";
import type { DeviceView } from "../devices/queries";
import { dateTime } from "../devices/words";
import { tookText } from "../jobs/words";
import { remoteSessionsQueryOptions, useEndRemoteSession, type RemoteSessionView } from "./queries";
import { stateText } from "./words";

/** How a device without H.264 gets it, which Windows Server is until then. */
function NoH264() {
  return (
    <Alert variant="light" icon={<IconInfoCircle aria-hidden />} title="Smoother Sessions">
      <Text size="sm">
        This device has no H.264 encoder, so its screen is sent with Outpost&apos;s own codec. Adding
        Media Foundation to Windows makes sessions smoother. On Windows Server, run{" "}
        <Code>Install-WindowsFeature Server-Media-Foundation</Code> in PowerShell as administrator
        and restart the device. On an N edition of Windows, add Media Feature Pack under Optional
        Features in Settings.
      </Text>
    </Alert>
  );
}

/** Who had a remote desktop session with a device. */
export function RemoteSessions({ device }: { device: DeviceView }) {
  const mayEnd = useCan("remote.connect");
  const sessions = useQuery(remoteSessionsQueryOptions(device.id));
  const end = useEndRemoteSession();
  const now = useNow(sessions.data?.some((s) => s.ended_at === null) ?? false);
  const columns: Column<RemoteSessionView>[] = [
    {
      key: "who",
      header: "User",
      render: (s) => (
        <Anchor
          size="sm"
          renderRoot={(props) => (
            <Link
              to="/devices/$shortId/remote-sessions/$sessionId"
              params={{ shortId: String(device.short_id), sessionId: s.id }}
              {...props}
            />
          )}
        >
          {s.user.name}
        </Anchor>
      ),
    },
    {
      key: "started",
      header: "Started",
      width: "12rem",
      render: (s) => dateTime(s.started_at ?? s.created_at),
    },
    {
      key: "duration",
      header: "Duration",
      width: "8rem",
      render: (s) => tookText(s.started_at, s.ended_at, now),
    },
    {
      key: "ended",
      header: "Ended",
      render: stateText,
    },
    {
      key: "end",
      header: "",
      width: "9rem",
      render: (s) =>
        mayEnd &&
        s.ended_at === null && (
          <Button
            variant="default"
            size="compact-sm"
            aria-label={`End the session of ${s.user.name}`}
            loading={end.isPending && end.variables === s.id}
            onClick={() => {
              end.mutate(s.id);
            }}
          >
            End Session
          </Button>
        ),
    },
  ];
  if (sessions.data === undefined) return <Pending what="The list" error={sessions.error} />;
  if (sessions.data.length === 0) {
    return (
      <Text size="sm" c="dimmed">
        Nobody has had a remote desktop session with it yet.
      </Text>
    );
  }
  // As the latest one that got so far found it: it may have been added since.
  const latest = sessions.data.find((s) => s.codec !== "");
  return (
    <Stack gap="md">
      {latest?.lacks_h264 === "device" && <NoH264 />}
      {end.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {end.error.message}
        </Alert>
      )}
      <DataTable
        id="remote-sessions"
        label="Remote Sessions"
        columns={columns}
        rows={sessions.data}
        rowKey={(s) => s.id}
        minWidth="50rem"
      />
    </Stack>
  );
}
