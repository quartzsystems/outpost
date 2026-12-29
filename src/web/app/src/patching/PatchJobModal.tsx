// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, List, Loader, Modal, Select, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { WaitSelect } from "../jobs/WaitSelect";
import { SaveError } from "../policies/PolicyFields";
import { patchPreviewQueryOptions, usePatchJob, type PatchAction } from "./queries";
import { ACTION, summaryText } from "./words";

interface Device {
  id: string;
  name: string;
}

/** Asks before devices assess, install or restart; closed while null. */
export function PatchJobModal({
  action,
  devices,
  onClose,
}: {
  action: PatchAction | null;
  devices: readonly Device[];
  onClose: () => void;
}) {
  return (
    <Modal
      opened={action !== null}
      onClose={onClose}
      title={action === null ? "" : ACTION[action]}
      centered
    >
      {action !== null && <Ask action={action} devices={devices} onClose={onClose} />}
    </Modal>
  );
}

const ABOUT: Record<PatchAction, string> = {
  assess: "The devices look for the updates they need. Nothing is installed.",
  install_all:
    "Everything that is Pending or Missing is installed now, whatever the policy's schedule says.",
  restart: "Whoever works on them may lose what they have not saved.",
};

const DELAYS = [
  { value: "0", label: "At once" },
  { value: "300", label: "After 5 minutes" },
  { value: "900", label: "After 15 minutes" },
  { value: "1800", label: "After 30 minutes" },
  { value: "3600", label: "After an hour" },
];

const DAY = 86_400;
/** More than this many are not named. */
const NAMED = 12;

function names(devices: readonly Device[]): string {
  const named = devices.slice(0, NAMED).map((d) => d.name);
  const more = devices.length - named.length;
  return more === 0 ? named.join(", ") : `${named.join(", ")} and ${String(more)} more`;
}

function Ask({
  action,
  devices: given,
  onClose,
}: {
  action: PatchAction;
  devices: readonly Device[];
  onClose: () => void;
}) {
  // As they were chosen: the list behind this goes on changing.
  const [devices] = useState(given);
  const ids = devices.map((d) => d.id);
  const preview = useQuery(patchPreviewQueryOptions(action, ids));
  const run = usePatchJob();
  const restart = action === "restart";
  // Nobody expects a restart the day after.
  const [wait, setWait] = useState<number | null>(restart ? null : DAY);
  const [delay, setDelay] = useState("0");
  const s = preview.data;
  const acts = s === undefined ? 0 : wait === null ? s.runs - s.offline : s.runs;
  const skipped = new Set(s?.skipped_devices.map((d) => d.device_id));
  return (
    <Stack gap="md">
      <SaveError error={preview.error ?? run.error} />
      {s === undefined ? (
        preview.error === null && <Loader size="sm" aria-label="Counting devices" />
      ) : (
        <>
          <Text size="sm" aria-live="polite">
            {s.runs === 0 ? "None of the devices can do this." : summaryText(s, wait !== null)}
          </Text>
          {restart && s.runs > 0 && (
            <Text size="sm">
              Restart <strong>{names(devices.filter((d) => !skipped.has(d.id)))}</strong>?
            </Text>
          )}
          {s.skipped > 0 && (
            <Stack gap={4}>
              <Text size="sm" fw={500}>
                Skipped: {s.skipped}
              </Text>
              <List size="sm">
                {s.skipped_devices.slice(0, NAMED).map((d) => (
                  <List.Item key={d.device_id}>
                    {d.name}: {d.reason}
                  </List.Item>
                ))}
                {s.skipped > NAMED && <List.Item>And {s.skipped - NAMED} more</List.Item>}
              </List>
            </Stack>
          )}
        </>
      )}
      <Text size="sm" c="dimmed">
        {ABOUT[action]}
      </Text>
      {restart && (
        <Select
          label="When"
          allowDeselect={false}
          maw="20rem"
          data={DELAYS}
          value={delay}
          onChange={(v) => {
            setDelay(v ?? "0");
          }}
        />
      )}
      <WaitSelect value={wait} onChange={setWait} />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          {...(restart ? { color: "red.8" } : {})}
          disabled={acts === 0}
          loading={run.isPending}
          onClick={() => {
            run.mutate(
              { action, device_ids: ids, delay_seconds: Number(delay), wait_seconds: wait },
              { onSuccess: onClose },
            );
          }}
        >
          {ACTION[action]}
        </Button>
      </Group>
    </Stack>
  );
}
