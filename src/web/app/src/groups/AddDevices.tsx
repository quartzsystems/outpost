// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Modal, Stack } from "@mantine/core";
import { useState } from "react";
import type { DeviceView } from "../devices/queries";
import { DevicePicker } from "../jobs/TargetFields";
import { SaveError } from "../policies/PolicyFields";
import { useChangeMembers, type DeviceGroup } from "./queries";

/** Whether a group's scope can hold the device. */
const fits = (g: DeviceGroup, d: DeviceView) =>
  g.scope.kind === "all" ||
  (g.scope.kind === "company" ? g.scope.company_id === d.company.id : g.scope.site_id === d.site.id);

/** Finds devices to put into this group; closed while there is none. */
export function AddDevices({ to, onClose }: { to: DeviceGroup | null; onClose: () => void }) {
  return (
    <Modal opened={to !== null} onClose={onClose} title="Add Devices" centered>
      {to !== null && <Finder to={to} onClose={onClose} />}
    </Modal>
  );
}

function Finder({ to, onClose }: { to: DeviceGroup; onClose: () => void }) {
  const add = useChangeMembers();
  const [devices, setDevices] = useState<string[]>([]);
  return (
    <Stack gap="md">
      <SaveError error={add.error} />
      <DevicePicker
        value={devices}
        onChange={setDevices}
        companyId={to.company_id ?? undefined}
        fits={(d) => fits(to, d)}
      />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={devices.length === 0}
          loading={add.isPending}
          onClick={() => {
            add.mutate({ group: to.id, devices, join: true }, { onSuccess: onClose });
          }}
        >
          Add
        </Button>
      </Group>
    </Stack>
  );
}
