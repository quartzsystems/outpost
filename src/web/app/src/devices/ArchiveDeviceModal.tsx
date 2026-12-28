// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useArchiveDevice, type DeviceView } from "./queries";

/** Asks before archiving a device. */
export function ArchiveDeviceModal({
  device,
  opened,
  onClose,
  onArchived,
}: {
  device: DeviceView;
  opened: boolean;
  onClose: () => void;
  onArchived: () => void;
}) {
  const archive = useArchiveDevice();
  const close = () => {
    archive.reset();
    onClose();
  };
  return (
    <Modal opened={opened} onClose={close} title="Archive Device" centered>
      <Stack gap="md">
        {archive.error !== null && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {archive.error.message}
          </Alert>
        )}
        <Text size="sm">
          Archive <strong>{device.friendly_name}</strong>? Its agents are disconnected and refused
          from then on. They stay installed until someone removes them; installing them again adds
          a new device.
        </Text>
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={close} data-autofocus>
            Cancel
          </Button>
          <Button
            color="red.8"
            loading={archive.isPending}
            onClick={() => {
              archive.mutate(device.id, { onSuccess: onArchived });
            }}
          >
            Archive
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
