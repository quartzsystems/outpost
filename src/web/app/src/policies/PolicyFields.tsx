// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What the forms of both sorts of policy share.

import { Alert, Box, Button, Group, Paper, Stack, Text, Title } from "@mantine/core";
import { IconAlertCircle, IconCheck } from "@tabler/icons-react";
import type { ReactNode } from "react";

/** One part of a policy. */
export function Section({
  title,
  action,
  dimmed = false,
  children,
}: {
  title: string;
  action?: ReactNode;
  dimmed?: boolean;
  children: ReactNode;
}) {
  return (
    <Paper withBorder p="md" component="section" aria-label={title}>
      <Box opacity={dimmed ? 0.55 : undefined}>
        <Stack gap="sm">
          <Group justify="space-between">
            <Title order={2} size="h4">
              {title}
            </Title>
            {action}
          </Group>
          {children}
        </Stack>
      </Box>
    </Paper>
  );
}

export function SaveError({ error }: { error: Error | null }) {
  if (error === null) return null;
  return (
    <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
      {error.message}
    </Alert>
  );
}

/** Save and Cancel, and that it was saved. */
export function SaveBar({
  dirty,
  saving,
  saved,
  onCancel,
}: {
  dirty: boolean;
  saving: boolean;
  saved: boolean;
  onCancel: () => void;
}) {
  return (
    <Group gap="sm">
      <Button type="submit" loading={saving} disabled={!dirty}>
        Save
      </Button>
      <Button variant="default" disabled={!dirty || saving} onClick={onCancel}>
        Cancel
      </Button>
      {saved && (
        <Group gap={4} c="teal">
          <IconCheck size="1rem" aria-hidden />
          <Text size="sm">Saved</Text>
        </Group>
      )}
    </Group>
  );
}
