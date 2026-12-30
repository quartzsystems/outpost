// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Button, Divider, Group, Popover, ScrollArea, Stack, Text } from "@mantine/core";
import {
  IconChevronDown,
  IconCopy,
  IconPlus,
  IconStar,
  IconStarFilled,
} from "@tabler/icons-react";
import { useState, type ReactNode } from "react";
import { SaveError } from "../policies/PolicyFields";
import { BUILT_IN, tableOf, useStarView, type BuiltIn, type DeviceTable, type OwnView } from "./views";
import { ViewModal, type Editing } from "./ViewModal";

function Heading({ children }: { children: ReactNode }) {
  return (
    <Text size="xs" fw={600} c="dimmed" px="xs">
      {children}
    </Text>
  );
}

const copy = (t: DeviceTable): DeviceTable => ({
  ...t,
  name: `Copy of ${t.name}`,
  opens_first: false,
});

/** The Views button: shows any view, and makes, changes and stars one's own. */
export function ViewsMenu({
  views,
  chosen,
  onChoose,
}: {
  views: readonly OwnView[];
  chosen: string;
  onChoose: (view: string) => void;
}) {
  const [opened, setOpened] = useState(false);
  const [editing, setEditing] = useState<Editing | null>(null);
  const star = useStarView();
  const shown = views.find((v) => v.id === chosen);

  const edit = (next: Editing) => {
    setOpened(false);
    setEditing(next);
  };
  const row = (value: string, name: string, actions: ReactNode) => (
    <Group key={value} gap={4} wrap="nowrap">
      <Button
        variant={value === chosen ? "light" : "subtle"}
        color="gray"
        size="compact-sm"
        justify="flex-start"
        fullWidth
        aria-pressed={value === chosen}
        onClick={() => {
          onChoose(value);
          setOpened(false);
        }}
      >
        {name}
      </Button>
      {actions}
    </Group>
  );

  return (
    <>
      <Popover opened={opened} onChange={setOpened} position="bottom-end" trapFocus width="20rem">
        <Popover.Target>
          <Button
            variant="default"
            style={{ flex: "none" }}
            rightSection={<IconChevronDown aria-hidden size="1rem" />}
            onClick={() => {
              setOpened(!opened);
            }}
          >
            {/* One that is no tab is named here. */}
            {shown === undefined || shown.starred ? "Views" : `Views: ${shown.name}`}
          </Button>
        </Popover.Target>
        <Popover.Dropdown p="xs" aria-label="Views">
          <Stack gap="xs">
            <Heading>Default Views</Heading>
            {(Object.keys(BUILT_IN) as BuiltIn[]).map((key) =>
              row(
                key,
                BUILT_IN[key].name,
                <ActionIcon
                  variant="subtle"
                  color="gray"
                  aria-label={`Duplicate ${BUILT_IN[key].name}`}
                  onClick={() => {
                    edit({ id: null, table: copy(BUILT_IN[key]) });
                  }}
                >
                  <IconCopy aria-hidden size="1rem" stroke={1.75} />
                </ActionIcon>,
              ),
            )}
            <Heading>My Views</Heading>
            {views.length === 0 && (
              <Text size="sm" c="dimmed" px="xs">
                None yet.
              </Text>
            )}
            <ScrollArea.Autosize mah="20rem">
              <Stack gap={4}>
                {views.map((v) =>
                  row(
                    v.id,
                    v.name,
                    <>
                      <ActionIcon
                        variant="subtle"
                        color={v.starred ? "yellow" : "gray"}
                        aria-label={`Show ${v.name} as a tab`}
                        aria-pressed={v.starred}
                        disabled={star.isPending}
                        onClick={() => {
                          star.mutate({ id: v.id, starred: !v.starred });
                        }}
                      >
                        {v.starred ? (
                          <IconStarFilled aria-hidden size="1rem" />
                        ) : (
                          <IconStar aria-hidden size="1rem" stroke={1.75} />
                        )}
                      </ActionIcon>
                      <Button
                        variant="subtle"
                        size="compact-sm"
                        style={{ flex: "none" }}
                        aria-label={`Edit ${v.name}`}
                        onClick={() => {
                          edit({ id: v.id, table: tableOf(v) });
                        }}
                      >
                        Edit
                      </Button>
                    </>,
                  ),
                )}
              </Stack>
            </ScrollArea.Autosize>
            <SaveError error={star.error} />
            <Divider />
            <Button
              variant="subtle"
              size="compact-sm"
              justify="flex-start"
              leftSection={<IconPlus aria-hidden size="1rem" />}
              onClick={() => {
                edit({ id: null, table: { ...BUILT_IN.general, name: "" } });
              }}
            >
              Add View
            </Button>
          </Stack>
        </Popover.Dropdown>
      </Popover>
      <ViewModal
        editing={editing}
        onClose={() => {
          setEditing(null);
        }}
        onSaved={(view) => {
          setEditing(null);
          onChoose(view.id);
        }}
        onDeleted={(id) => {
          setEditing(null);
          if (id === chosen) onChoose("general");
        }}
        onDuplicate={(table) => {
          setEditing({ id: null, table: copy(table) });
        }}
      />
    </>
  );
}
