// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Modal, Stack, Text } from "@mantine/core";
import { SaveError } from "../policies/PolicyFields";
import { useDeleteGroups, type DeviceGroup } from "./queries";

/** Asks before deleting groups; closed while there are none. */
export function DeleteGroups({
  groups,
  onClose,
  onDeleted,
}: {
  groups: readonly DeviceGroup[];
  onClose: () => void;
  onDeleted: () => void;
}) {
  return (
    <Modal
      opened={groups.length > 0}
      onClose={onClose}
      title={groups.length > 1 ? "Delete Groups" : "Delete Group"}
      centered
    >
      {groups.length > 0 && <Ask groups={groups} onClose={onClose} onDeleted={onDeleted} />}
    </Modal>
  );
}

function Ask({
  groups,
  onClose,
  onDeleted,
}: {
  groups: readonly DeviceGroup[];
  onClose: () => void;
  onDeleted: () => void;
}) {
  const remove = useDeleteGroups();
  return (
    <Stack gap="md">
      <SaveError error={remove.error} />
      <Text size="sm">
        Delete <strong>{groups.map((g) => g.name).join(", ")}</strong>? The devices stay. A group
        that something uses cannot be deleted.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(
              groups.map((g) => g.id),
              { onSuccess: onDeleted },
            );
          }}
        >
          Delete
        </Button>
      </Group>
    </Stack>
  );
}
