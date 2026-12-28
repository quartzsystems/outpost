// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, NumberInput, Paper, Stack, Text, Title } from "@mantine/core";
import { IconCheck } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { RequirePermission } from "../auth/guards";
import { ErrorAlert, Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { taskSettingsQueryOptions, useUpdateTaskSettings, type TaskSettings } from "../tasks/queries";

/** As the server allows. */
const DAYS = { min: 1, max: 3650 } as const;

/** Settings / Tasks: how long what tasks print is kept. */
export function TaskSettingsPage() {
  return (
    <RequirePermission permission="settings.manage">
      <Page />
    </RequirePermission>
  );
}

function Page() {
  usePageTitle("Tasks");
  const settings = useQuery(taskSettingsQueryOptions);
  return (
    <Stack gap="md" maw="40rem">
      <Title order={1}>Tasks</Title>
      {settings.data === undefined ? (
        <Pending what="The settings" error={settings.error} />
      ) : (
        <SettingsForm saved={settings.data} />
      )}
    </Stack>
  );
}

function SettingsForm({ saved }: { saved: TaskSettings }) {
  const update = useUpdateTaskSettings();
  const [days, setDays] = useState<number | string>(saved.output_days);
  const valid =
    typeof days === "number" && Number.isInteger(days) && days >= DAYS.min && days <= DAYS.max;
  const dirty = days !== saved.output_days;
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (valid) update.mutate({ output_days: days });
      }}
    >
      <Stack gap="md">
        {update.isError && <ErrorAlert>{update.error.message}</ErrorAlert>}
        <Paper withBorder p="md">
          <NumberInput
            label="Keep Output For"
            description={`Days, from ${String(DAYS.min)} to ${String(DAYS.max)}. Older output is deleted; Task History itself stays.`}
            min={DAYS.min}
            max={DAYS.max}
            allowDecimal={false}
            allowNegative={false}
            clampBehavior="none"
            maw="16rem"
            error={valid ? null : `Enter a number from ${String(DAYS.min)} to ${String(DAYS.max)}.`}
            value={days}
            onChange={setDays}
          />
        </Paper>
        <Group gap="sm">
          <Button type="submit" loading={update.isPending} disabled={!dirty || !valid}>
            Save
          </Button>
          {update.isSuccess && !dirty && (
            <Group gap={4} c="teal">
              <IconCheck size="1rem" aria-hidden />
              <Text size="sm">Saved</Text>
            </Group>
          )}
        </Group>
      </Stack>
    </form>
  );
}
