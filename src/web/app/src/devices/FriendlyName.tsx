// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Text, TextInput, UnstyledButton } from "@mantine/core";
import { useRef, useState } from "react";
import { useCan } from "../auth/guards";
import { useUpdateDevice, type DeviceView } from "./queries";

/**
 * A device's friendly name. For users who may manage devices, clicking it
 * edits it in place: Enter or leaving the field saves, Escape does not.
 */
export function FriendlyName({ device }: { device: DeviceView }) {
  const canEdit = useCan("devices.manage") && device.archived_at === null;
  const [draft, setDraft] = useState<string | null>(null);
  const update = useUpdateDevice();
  // Removing the focused field blurs it, which must not save again.
  const done = useRef(true);

  if (!canEdit) {
    return (
      <Text size="sm" truncate>
        {device.friendly_name}
      </Text>
    );
  }
  if (draft === null) {
    return (
      <UnstyledButton
        fz="sm"
        maw="100%"
        display="block"
        aria-label={`Edit friendly name of ${device.name}: ${device.friendly_name}`}
        onClick={() => {
          done.current = false;
          update.reset();
          setDraft(device.friendly_name);
        }}
      >
        <Text size="sm" truncate>
          {device.friendly_name}
        </Text>
      </UnstyledButton>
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
        if (e.key === "Enter") save();
        if (e.key === "Escape") cancel();
      }}
    />
  );
}
