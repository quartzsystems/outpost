// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Stack, Text, Title } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import type { DeviceView } from "../devices/queries";
import { dateTime } from "../devices/words";
import {
  remoteCredentialsQueryOptions,
  useForgetRemoteCredentials,
  type RemoteCredentials,
} from "./queries";

/** Which technicians have credentials stored on a device, and never what they are. */
export function StoredCredentials({ device }: { device: DeviceView }) {
  const mayForget = useCan("devices.manage");
  const { data, error } = useQuery(remoteCredentialsQueryOptions(device.id));
  const forget = useForgetRemoteCredentials(device.id);
  const [asked, setAsked] = useState<RemoteCredentials | null>(null);
  const close = () => {
    setAsked(null);
    forget.reset();
  };
  if (data === undefined && error === null) return null;
  const columns: Column<RemoteCredentials>[] = [
    { key: "who", header: "User", render: (c) => c.user.name },
    { key: "at", header: "Stored", width: "14rem", render: (c) => dateTime(c.stored_at) },
    {
      key: "forget",
      header: "",
      width: "16rem",
      render: (c) =>
        c.forgetting ? (
          <Text size="sm" c="dimmed">
            Forgotten once it is online
          </Text>
        ) : (
          mayForget && (
            <Button
              variant="default"
              size="compact-sm"
              aria-label={`Forget the credentials of ${c.user.name}`}
              onClick={() => {
                setAsked(c);
              }}
            >
              Forget
            </Button>
          )
        ),
    },
  ];
  return (
    <Stack gap="xs" component="section" aria-label="Stored Credentials">
      <Title order={2} size="h4">
        Stored Credentials
      </Title>
      {error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {error.message}
        </Alert>
      )}
      {data?.length === 0 && (
        <Text size="sm" c="dimmed">
          No technician has credentials stored on it.
        </Text>
      )}
      {data !== undefined && data.length > 0 && (
        <DataTable
          id="remote-credentials"
          label="Stored Credentials"
          columns={columns}
          rows={data}
          rowKey={(c) => c.user.id}
          minWidth="36rem"
        />
      )}
      <Modal opened={asked !== null} onClose={close} title="Forget Credentials" centered>
        <Stack gap="md">
          <Text size="sm">
            {asked?.user.name} has to enter them again to sign in to this device with them.
          </Text>
          {forget.error !== null && (
            <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
              {forget.error.message}
            </Alert>
          )}
          <Group justify="flex-end">
            <Button variant="default" onClick={close}>
              Cancel
            </Button>
            <Button
              color="red.8"
              loading={forget.isPending}
              onClick={() => {
                if (asked !== null) forget.mutate(asked.user.id, { onSuccess: close });
              }}
            >
              Forget
            </Button>
          </Group>
        </Stack>
      </Modal>
    </Stack>
  );
}
