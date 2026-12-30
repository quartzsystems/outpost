// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Badge, Button, Group, Modal, Stack, Text, Tooltip } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useState } from "react";
import { useUninstall, type DeviceView } from "./queries";
import { dateTime } from "./words";

/** More than this many are not named. */
const NAMED = 12;

/** Asks before Outpost is removed from devices. */
export function UninstallModal({
  devices,
  opened,
  onClose,
}: {
  devices: readonly DeviceView[];
  opened: boolean;
  onClose: () => void;
}) {
  return (
    <Modal opened={opened} onClose={onClose} title="Uninstall Agent" centered>
      <Ask devices={devices} onClose={onClose} />
    </Modal>
  );
}

function Ask({ devices: given, onClose }: { devices: readonly DeviceView[]; onClose: () => void }) {
  // As they were chosen: the list behind this goes on changing.
  const [devices] = useState(given);
  const order = useUninstall("order");
  const one = devices.length === 1;
  const offline = devices.filter((d) => !d.agents.rmm.online).length;
  return (
    <Stack gap="md">
      {order.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {order.error.message}
        </Alert>
      )}
      <Text size="sm">
        Remove Outpost from{" "}
        <strong>
          {devices.length > NAMED
            ? `${String(devices.length)} devices`
            : devices.map((d) => d.friendly_name).join(", ")}
        </strong>
        ? Both agents are uninstalled, Windows Update gets its own settings back, and{" "}
        {one ? "the device leaves" : "the devices leave"} the list.
      </Text>
      {offline > 0 && (
        <Text size="sm" c="dimmed">
          {one
            ? "It is offline. It is uninstalled when it connects again."
            : `${String(offline)} of them ${offline === 1 ? "is" : "are"} offline. Those are uninstalled when they connect again.`}
        </Text>
      )}
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={order.isPending}
          onClick={() => {
            order.mutate(
              devices.map((d) => d.id),
              { onSuccess: onClose },
            );
          }}
        >
          Uninstall
        </Button>
      </Group>
    </Stack>
  );
}

/** Shown beside the name while a device is to be uninstalled, or could not be. */
export function UninstallBadge({ uninstall }: { uninstall: DeviceView["uninstall"] }) {
  if (uninstall === null) return null;
  const failed = uninstall.state === "failed";
  return (
    <Tooltip
      label={`Ordered by ${uninstall.user_name}, ${dateTime(uninstall.ordered_at) ?? ""}`}
      openDelay={200}
    >
      <Badge color={failed ? "red" : "orange"} variant="light" size="sm" style={{ flex: "none" }}>
        {failed ? "Uninstall failed" : "Uninstall pending"}
      </Badge>
    </Tooltip>
  );
}

/** On a device's page: what became of the order, and a way to take it back. */
export function UninstallNotice({
  device,
  canManage,
}: {
  device: DeviceView;
  canManage: boolean;
}) {
  const cancel = useUninstall("cancel");
  const u = device.uninstall;
  if (u === null) return null;
  const failed = u.state === "failed";
  return (
    <Alert
      color={failed ? "red" : "orange"}
      variant="light"
      icon={<IconAlertCircle aria-hidden />}
      title={failed ? "Uninstall failed" : "Uninstall pending"}
    >
      <Stack gap="sm" align="flex-start">
        <Text size="sm">
          {failed
            ? `Outpost could not be removed: ${u.reason ?? ""}. Nothing has changed on the device.`
            : `${u.user_name} ordered it on ${dateTime(u.ordered_at) ?? ""}. ${
                device.agents.rmm.online
                  ? "An agent that is too old for it updates itself first."
                  : "The device gets the order when it connects."
              }`}
        </Text>
        {cancel.error !== null && <Text size="sm">{cancel.error.message}</Text>}
        {canManage && (
          <Button
            size="xs"
            variant="default"
            loading={cancel.isPending}
            onClick={() => {
              cancel.mutate([device.id]);
            }}
          >
            {failed ? "Dismiss" : "Cancel Uninstall"}
          </Button>
        )}
      </Stack>
    </Alert>
  );
}
