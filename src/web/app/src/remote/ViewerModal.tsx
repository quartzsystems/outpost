// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Stack, Text } from "@mantine/core";
import { IconAlertCircle, IconDownload } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import type { DeviceView } from "../devices/queries";
import { openViewer } from "./open";
import { remoteSessionQueryOptions, useStartRemoteSession } from "./queries";

/** How long the viewer has to join before this asks whether there is one. */
const VIEWER_WITHIN = 5000;
const LOOK_EVERY = 1000;
const DOWNLOAD = "/download/viewer/windows";

/**
 * Starts a remote desktop session with a device. Shows nothing if the viewer
 * opens and joins, and otherwise how to get it.
 */
export function useRemoteDesktop(device: DeviceView) {
  const start = useStartRemoteSession();
  const [late, setLate] = useState(false);
  const id = start.data?.id;
  const session = useQuery({
    ...remoteSessionQueryOptions(id ?? ""),
    enabled: id !== undefined,
    refetchInterval: ({ state: { data } }) =>
      data !== undefined && (data.started_at !== null || data.ended_at !== null)
        ? false
        : LOOK_EVERY,
  });
  const waiting = id !== undefined && (session.data?.started_at ?? null) === null;
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setTimeout(() => {
      setLate(true);
    }, VIEWER_WITHIN);
    return () => {
      window.clearTimeout(timer);
    };
  }, [waiting, id]);

  const open = () => {
    setLate(false);
    start.mutate(device.id, {
      onSuccess: ({ link }) => {
        openViewer(link);
      },
    });
  };
  const close = () => {
    setLate(false);
    start.reset();
  };
  const ended = session.data?.ended_at == null ? null : session.data.end_reason;
  const modal = (
    <Modal
      opened={start.error !== null || (waiting && late)}
      onClose={close}
      title="Remote Desktop"
      centered
    >
      <Stack gap="md">
        {start.error !== null ? (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {start.error.message}
          </Alert>
        ) : (
          <>
            <Text size="sm">
              {ended === null
                ? `Waiting for Outpost Viewer to connect to ${device.name}. If your browser asks, let it open the viewer.`
                : `The session with ${device.name} did not begin: ${ended}.`}
            </Text>
            <Text size="sm" c="dimmed">
              No viewer yet? Download it for Windows, open it once, and try again.
            </Text>
          </>
        )}
        <Group justify="flex-end" gap="sm">
          {start.error === null && (
            <Button
              component="a"
              variant="default"
              href={DOWNLOAD}
              download
              leftSection={<IconDownload aria-hidden size="1rem" />}
            >
              Download
            </Button>
          )}
          <Button loading={start.isPending} onClick={open} data-autofocus>
            Try Again
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
  return { open, modal, starting: start.isPending };
}
