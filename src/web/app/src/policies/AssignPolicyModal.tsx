// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Select, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { DeviceView } from "../devices/queries";
import { INHERIT } from "./PolicyPicker";
import { policiesQueryOptions, useAssignPolicy } from "./queries";

/** Gives the devices a policy of their own, or lets them inherit; closed while there are none. */
export function AssignPolicyModal({
  devices,
  onClose,
}: {
  devices: readonly DeviceView[];
  onClose: () => void;
}) {
  return (
    <Modal opened={devices.length > 0} onClose={onClose} title="Assign Policy" centered>
      {devices.length > 0 && <Assign devices={devices} onClose={onClose} />}
    </Modal>
  );
}

function Assign({ devices, onClose }: { devices: readonly DeviceView[]; onClose: () => void }) {
  const policies = useQuery(policiesQueryOptions);
  const assign = useAssignPolicy();
  const [choice, setChoice] = useState<string | null>(null);
  const error = assign.error ?? policies.error;
  return (
    <Stack gap="md">
      {error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {error.message}
        </Alert>
      )}
      <Text size="sm">
        {devices.length === 1 ? (
          <>
            For <strong>{devices[0]?.name}</strong>.
          </>
        ) : (
          `For the ${String(devices.length)} selected devices.`
        )}{" "}
        A policy of its own comes before those of a device&rsquo;s site and company.
      </Text>
      <Select
        label="Policy"
        placeholder="Choose a policy"
        data={[
          { value: INHERIT, label: "Inherit" },
          ...(policies.data ?? []).map((p) => ({ value: p.id, label: p.name })),
        ]}
        value={choice}
        onChange={setChoice}
        allowDeselect={false}
        data-autofocus
      />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={choice === null}
          loading={assign.isPending}
          onClick={() => {
            assign.mutate(
              {
                target: { kind: "devices", ids: devices.map((d) => d.id) },
                policy: choice === INHERIT ? null : choice,
              },
              { onSuccess: onClose },
            );
          }}
        >
          Assign
        </Button>
      </Group>
    </Stack>
  );
}
