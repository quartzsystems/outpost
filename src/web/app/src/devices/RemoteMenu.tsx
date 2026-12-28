// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Box, Button, Menu, Tooltip } from "@mantine/core";
import { IconChevronDown, IconScreenShare, IconTerminal2 } from "@tabler/icons-react";
import { useCan } from "../auth/guards";
import type { DeviceView } from "./queries";

/** Why no terminal can be opened, or null if one can. */
function whyNoTerminal(device: DeviceView): string | null {
  if (!device.policy.terminal) return `The policy ${device.policy.name} has Terminal off`;
  return device.agents.rmm.online ? null : "The device is offline";
}

/** The ways to work on a device from here. */
export function RemoteMenu({
  device,
  size = "compact-sm",
}: {
  device: DeviceView;
  size?: "compact-sm" | "sm";
}) {
  const canOpen = useCan("terminal.connect");
  const problem = whyNoTerminal(device);
  return (
    <Menu position="bottom-start" withinPortal>
      <Menu.Target>
        <Button
          variant="default"
          size={size}
          aria-label={`Remote for ${device.name}`}
          rightSection={<IconChevronDown aria-hidden size="0.875rem" />}
        >
          Remote
        </Button>
      </Menu.Target>
      <Menu.Dropdown>
        {canOpen &&
          (problem === null ? (
            <Menu.Item
              component="a"
              href={`/devices/${String(device.short_id)}/terminal`}
              target="_blank"
              // Each tab has a terminal of its own, so nothing is shared with it.
              rel="noopener"
              leftSection={<IconTerminal2 aria-hidden size="1rem" stroke={1.75} />}
            >
              Terminal
            </Menu.Item>
          ) : (
            <Unavailable label="Terminal" why={problem} icon={IconTerminal2} />
          ))}
        <Unavailable
          label="Remote Desktop"
          why="Arrives in a later release"
          icon={IconScreenShare}
        />
      </Menu.Dropdown>
    </Menu>
  );
}

function Unavailable({
  label,
  why,
  icon: Icon,
}: {
  label: string;
  why: string;
  icon: typeof IconTerminal2;
}) {
  return (
    // The box takes the pointer, which a disabled item does not.
    <Tooltip label={why} position="right">
      <Box>
        <Menu.Item disabled leftSection={<Icon aria-hidden size="1rem" stroke={1.75} />}>
          {label}
        </Menu.Item>
      </Box>
    </Tooltip>
  );
}
