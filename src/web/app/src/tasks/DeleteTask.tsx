// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Stack, Text } from "@mantine/core";
import { ErrorAlert } from "../components/States";
import { useDeleteTask } from "./queries";

/** Asks before a task is deleted. */
export function DeleteTask({
  task,
  onClose,
  onDeleted,
}: {
  task: { id: string; name: string };
  onClose: () => void;
  onDeleted: () => void;
}) {
  const remove = useDeleteTask();
  return (
    <Stack gap="md">
      {remove.isError && <ErrorAlert>{remove.error.message}</ErrorAlert>}
      <Text size="sm">
        Delete the task <strong>{task.name}</strong>? What it did stays in Task History. One that a
        scheduled task still uses cannot be deleted.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(task.id, { onSuccess: onDeleted });
          }}
        >
          Delete
        </Button>
      </Group>
    </Stack>
  );
}
