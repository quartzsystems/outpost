// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Box, Button, Menu, Tooltip } from "@mantine/core";
import { IconChevronDown, IconScreenShare, IconTerminal2 } from "@tabler/icons-react";

const ITEMS = [
  { label: "Terminal", icon: IconTerminal2 },
  { label: "Remote Desktop", icon: IconScreenShare },
];

/** The ways to work on a device from here. None are built yet. */
export function RemoteMenu({ name }: { name: string }) {
  return (
    <Menu position="bottom-start" withinPortal>
      <Menu.Target>
        <Button
          variant="default"
          size="compact-sm"
          aria-label={`Remote for ${name}`}
          rightSection={<IconChevronDown aria-hidden size="0.875rem" />}
        >
          Remote
        </Button>
      </Menu.Target>
      <Menu.Dropdown>
        {ITEMS.map(({ label, icon: Icon }) => (
          // The box takes the pointer, which a disabled item does not.
          <Tooltip key={label} label="Arrives in a later release" position="right">
            <Box>
              <Menu.Item disabled leftSection={<Icon aria-hidden size="1rem" stroke={1.75} />}>
                {label}
              </Menu.Item>
            </Box>
          </Tooltip>
        ))}
      </Menu.Dropdown>
    </Menu>
  );
}
