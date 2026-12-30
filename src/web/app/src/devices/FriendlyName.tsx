// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Group, Text, TextInput } from "@mantine/core";
import { IconPencil } from "@tabler/icons-react";
import { useRef, useState } from "react";
import { useCan } from "../auth/guards";
import classes from "./FriendlyName.module.css";
import { useUpdateDevice, type DeviceView } from "./queries";

/**
 * A device's friendly name. For users who may manage devices, a pencil beside
 * it edits it in place: Enter or leaving the field saves, Escape does not.
 */
export function FriendlyName({ device }: { device: DeviceView }) {
  const canEdit = useCan("devices.manage") && device.archived_at === null;
  const [draft, setDraft] = useState<string | null>(null);
  const update = useUpdateDevice();
  // Removing the focused field blurs it, which must not save again.
  const done = useRef(true);
  // Enter and Escape put the focus back on the pencil; leaving the field does not.
  const [back, setBack] = useState(false);

  if (!canEdit) {
    return (
      <Text size="sm" truncate>
        {device.friendly_name}
      </Text>
    );
  }
  if (draft === null) {
    return (
      <Group gap={4} wrap="nowrap" maw="100%" className={classes.name}>
        <Text size="sm" truncate>
          {device.friendly_name}
        </Text>
        <ActionIcon
          variant="subtle"
          color="gray"
          size="xs"
          className={classes.pencil}
          aria-label={`Edit friendly name of ${device.name}`}
          autoFocus={back}
          onClick={() => {
            done.current = false;
            update.reset();
            setBack(false);
            setDraft(device.friendly_name);
          }}
        >
          <IconPencil aria-hidden size="0.875rem" stroke={1.75} />
        </ActionIcon>
      </Group>
    );
  }

  const cancel = () => {
    done.current = true;
    setDraft(null);
  };
  const save = () => {
    if (done.current || update.isPending) return;
    const name = draft.trim();
    if (name === "" || name === device.friendly_name) {
      cancel();
      return;
    }
    update.mutate({ id: device.id, body: { friendly_name: name } }, { onSuccess: cancel });
  };
  return (
    <TextInput
      size="xs"
      aria-label={`Friendly name of ${device.name}`}
      autoFocus
      value={draft}
      disabled={update.isPending}
      error={update.error?.message}
      onChange={(e) => {
        setDraft(e.currentTarget.value);
      }}
      onFocus={(e) => {
        e.currentTarget.select();
      }}
      onBlur={save}
      onKeyDown={(e) => {
        if (e.key !== "Enter" && e.key !== "Escape") return;
        setBack(true);
        if (e.key === "Enter") save();
        else cancel();
      }}
    />
  );
}
