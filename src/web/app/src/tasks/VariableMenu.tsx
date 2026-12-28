// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Button, Code, Menu, ScrollArea, Text, Tooltip } from "@mantine/core";
import { IconAt } from "@tabler/icons-react";
import { variableGroups, type Variables } from "./variables";

/** Offers every variable, so that nobody has to remember names. */
export function VariableMenu({
  variables,
  label,
  onPick,
  compact = false,
}: {
  variables: Variables;
  label: string;
  onPick: (name: string) => void;
  /** Only the icon, for beside a field. */
  compact?: boolean;
}) {
  return (
    <Menu position="bottom-end" withinPortal>
      <Menu.Target>
        {compact ? (
          <Tooltip label={label} openDelay={400}>
            <ActionIcon variant="subtle" color="gray" aria-label={label}>
              <IconAt aria-hidden size="1rem" stroke={1.75} />
            </ActionIcon>
          </Tooltip>
        ) : (
          <Button
            variant="default"
            size="xs"
            leftSection={<IconAt aria-hidden size="1rem" stroke={1.75} />}
          >
            {label}
          </Button>
        )}
      </Menu.Target>
      <Menu.Dropdown>
        <ScrollArea.Autosize mah="20rem" type="auto">
          {variableGroups(variables).map(({ group, items }) => (
            <div key={group}>
              <Menu.Label>{group}</Menu.Label>
              {items.map((v) => (
                <Menu.Item
                  key={v.name}
                  onClick={() => {
                    onPick(v.name);
                  }}
                >
                  <Code>{v.name}</Code>{" "}
                  <Text span size="xs" c="dimmed">
                    {v.about}
                  </Text>
                </Menu.Item>
              ))}
            </div>
          ))}
        </ScrollArea.Autosize>
      </Menu.Dropdown>
    </Menu>
  );
}
