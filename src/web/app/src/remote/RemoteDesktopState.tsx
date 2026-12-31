// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, List, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import type { DeviceView } from "../devices/queries";
import { remoteAbilitiesQueryOptions } from "./queries";
import { abilityName } from "./words";

const INSTALL = "https://github.com/quartzsystems/outpost/blob/main/docs/INSTALL.md";

/** The part of the installation guide that says what to do about it, if there is one. */
function guide(device: DeviceView): string | null {
  switch (device.remote_desktop.state) {
    case "no_desktop":
    case "needs_consent":
    case "not_possible":
      return device.os_family === "linux" ? `${INSTALL}#remote-desktop-on-linux` : null;
    case "ready":
    case "needs_permission":
      return device.remote_desktop.note === null ? null : `${INSTALL}#remote-desktop-on-macos`;
    default:
      return null;
  }
}

/** Whether the device's screen can be shown, or why not, and what else it cannot do. */
export function RemoteDesktopState({ device }: { device: DeviceView }) {
  const { data } = useQuery(remoteAbilitiesQueryOptions(device.id));
  const { note, can_begin } = device.remote_desktop;
  const help = guide(device);
  const cannot = can_begin ? (data ?? []).filter((a) => a.unavailable !== null) : [];
  return (
    <Stack gap={2}>
      <Text size="sm">
        {can_begin && note === null ? "Ready" : note}
        {help !== null && (
          <>
            {" "}
            <Anchor size="sm" href={help} target="_blank" rel="noopener">
              What to do
            </Anchor>
          </>
        )}
      </Text>
      {cannot.length > 0 && (
        <details>
          <Text component="summary" size="sm" c="dimmed">
            Not on this device: {cannot.length}
          </Text>
          <List size="sm" listStyleType="none">
            {cannot.map((a) => (
              <List.Item key={a.can}>
                {abilityName(a.can)}: {a.unavailable}
              </List.Item>
            ))}
          </List>
        </details>
      )}
    </Stack>
  );
}
