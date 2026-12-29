// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Box, Tooltip } from "@mantine/core";
import { IconScreenShare } from "@tabler/icons-react";
import type { DeviceView } from "./queries";
import { statusText } from "./words";

/**
 * Green while the agent is connected, gray while not; the tooltip says since
 * when, and how many alerts are open.
 */
export function StatusDot({
  agent,
  alerts = 0,
}: {
  agent: DeviceView["agents"]["rmm"];
  alerts?: number;
}) {
  const text =
    alerts === 0
      ? statusText(agent)
      : `${statusText(agent)}, ${alerts === 1 ? "1 open alert" : `${String(alerts)} open alerts`}`;
  return (
    <Tooltip label={text} openDelay={200}>
      <Box
        role="img"
        aria-label={text}
        w="0.625rem"
        h="0.625rem"
        bdrs="50%"
        bg={agent.online ? "green.6" : "gray.6"}
        style={{ flex: "none" }}
      />
    </Tooltip>
  );
}

/** Shown beside the dot while somebody has a remote desktop session. */
export function Connected({ user }: { user: DeviceView["remote_user"] }) {
  if (user === null) return null;
  const text = `${user.user_name} is connected`;
  return (
    <Tooltip label={text} openDelay={200}>
      <Box role="img" aria-label={text} c="blue.5" display="flex" style={{ flex: "none" }}>
        <IconScreenShare aria-hidden size="0.875rem" />
      </Box>
    </Tooltip>
  );
}
