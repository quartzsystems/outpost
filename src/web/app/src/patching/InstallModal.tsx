// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, List, Modal, Stack, Text } from "@mantine/core";
import { useState } from "react";
import { WaitSelect } from "../jobs/WaitSelect";
import { devicesText } from "../jobs/words";
import { SaveError } from "../policies/PolicyFields";
import { useInstallUpdates, type DeviceUpdate } from "./queries";
import { updatesText } from "./words";

/** Asks before chosen updates are installed; closed while there are none. */
export function InstallModal({
  updates,
  onClose,
  onDone,
}: {
  updates: readonly DeviceUpdate[];
  onClose: () => void;
  onDone: () => void;
}) {
  return (
    <Modal opened={updates.length > 0} onClose={onClose} title="Install Updates" centered>
      {updates.length > 0 && <Ask updates={updates} onClose={onClose} onDone={onDone} />}
    </Modal>
  );
}

const DAY = 86_400;

function Ask({
  updates,
  onClose,
  onDone,
}: {
  updates: readonly DeviceUpdate[];
  onClose: () => void;
  onDone: () => void;
}) {
  const install = useInstallUpdates();
  const [wait, setWait] = useState<number | null>(DAY);
  const devices = new Set(updates.map((u) => u.device_id));
  const distinct = new Map(updates.map((u) => [u.id, u]));
  const [first] = updates;
  const excluded = [...distinct.values()].filter((u) => u.status === "excluded");
  return (
    <Stack gap="md">
      <SaveError error={install.error} />
      <Text size="sm">
        Install {updatesText(distinct.size)} on{" "}
        {devices.size === 1 ? <strong>{first?.device_name}</strong> : devicesText(devices.size)}{" "}
        now, whatever the policy&rsquo;s schedule says. A restart that is needed waits for the
        policy or for you.
      </Text>
      {excluded.length > 0 && (
        <Stack gap={4}>
          <Text size="sm" fw={500}>
            {excluded.length === 1 ? "One is excluded:" : "Some are excluded:"}
          </Text>
          <List size="sm">
            {excluded.map((u) => (
              <List.Item key={u.id}>
                {u.title}, by {u.excluded_by.join(", ")}
              </List.Item>
            ))}
          </List>
        </Stack>
      )}
      <WaitSelect value={wait} onChange={setWait} />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          loading={install.isPending}
          onClick={() => {
            install.mutate(
              {
                updates: updates.map((u) => ({ device_id: u.device_id, update_id: u.id })),
                wait_seconds: wait,
              },
              { onSuccess: onDone },
            );
          }}
        >
          {excluded.length > 0 ? "Install Anyway" : "Install"}
        </Button>
      </Group>
    </Stack>
  );
}
