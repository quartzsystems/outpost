// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Box, Tooltip } from "@mantine/core";
import type { DeviceView } from "./queries";
import { statusText } from "./words";

/** Green while the agent is connected, gray while not; the tooltip says since when. */
export function StatusDot({ agent }: { agent: DeviceView["agents"]["rmm"] }) {
  const text = statusText(agent);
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
