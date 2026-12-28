// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Modal, Select, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useAllCompanies } from "../auth/guards";
import type { DeviceView } from "../devices/queries";
import { DevicePicker } from "../jobs/TargetFields";
import { devicesText } from "../jobs/words";
import { SaveError } from "../policies/PolicyFields";
import { groupsQueryOptions, useChangeMembers, type DeviceGroup } from "./queries";

/** Puts the devices into a static group, or takes them out of one. */
export function MembersModal({
  how,
  devices,
  onClose,
}: {
  /** Closed while null. */
  how: "add" | "remove" | null;
  devices: readonly DeviceView[];
  onClose: () => void;
}) {
  return (
    <Modal
      opened={how !== null}
      onClose={onClose}
      title={how === "remove" ? "Remove from Group" : "Add to Group"}
      centered
    >
      {how !== null && <Choice join={how === "add"} devices={devices} onClose={onClose} />}
    </Modal>
  );
}

/** Whether a group's scope can hold the device. */
const fits = (g: DeviceGroup, d: DeviceView) =>
  g.scope.kind === "all" ||
  (g.scope.kind === "company" ? g.scope.company_id === d.company.id : g.scope.site_id === d.site.id);

function Choice({
  join,
  devices,
  onClose,
}: {
  join: boolean;
  devices: readonly DeviceView[];
  onClose: () => void;
}) {
  const everywhere = useAllCompanies();
  const groups = useQuery(groupsQueryOptions);
  const change = useChangeMembers();
  const [group, setGroup] = useState<string | null>(null);
  const offered = (groups.data ?? []).filter(
    (g) =>
      g.kind === "static" &&
      (g.scope.kind !== "all" || everywhere) &&
      (join ? devices.every((d) => fits(g, d)) : devices.some((d) => fits(g, d))),
  );
  return (
    <Stack gap="md">
      <SaveError error={groups.error ?? change.error} />
      <Text size="sm">
        {join ? "Add" : "Remove"} {devicesText(devices.length)}
        {join ? " to" : " from"} a static group.
      </Text>
      <Select
        label="Group"
        placeholder="Choose a group"
        searchable
        nothingFoundMessage="No static group can hold all of these devices"
        data={offered.map((g) => ({ value: g.id, label: g.name }))}
        value={group}
        onChange={setGroup}
      />
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={group === null}
          loading={change.isPending}
          onClick={() => {
            if (group === null) return;
            change.mutate(
              { group, devices: devices.map((d) => d.id), join },
              { onSuccess: onClose },
            );
          }}
        >
          {join ? "Add" : "Remove"}
        </Button>
      </Group>
    </Stack>
  );
}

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
