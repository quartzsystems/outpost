// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Anchor,
  Button,
  Center,
  Checkbox,
  Group,
  Loader,
  NumberInput,
  Paper,
  Stack,
  TagsInput,
  Text,
  Title,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconCheck } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import {
  alertSettingsQueryOptions,
  useUpdateAlertSettings,
  type AlertSettings,
} from "../alerts/queries";
import { RequirePermission } from "../auth/guards";
import { emailSettingsQueryOptions } from "../branding/queries";
import { usePageTitle } from "../components/usePageTitle";

const EMAIL = /^[^\s@]+@[^\s@]+$/;
/** As the server allows. */
const DAYS = { min: 1, max: 365 } as const;
const MAX_RECIPIENTS = 50;

/** Settings / Alerts: who hears of alerts, and how long measurements stay. */
export function AlertSettingsPage() {
  return (
    <RequirePermission permission="settings.manage">
      <Page />
    </RequirePermission>
  );
}

function Page() {
  usePageTitle("Alerts");
  const settings = useQuery(alertSettingsQueryOptions);
  return (
    <Stack gap="md" maw="40rem">
      <Title order={1}>Alerts</Title>
      {settings.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading" />
        </Center>
      )}
      {settings.isError && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The settings could not be loaded. {settings.error.message}
        </Alert>
      )}
      {settings.isSuccess && <SettingsForm saved={settings.data} />}
    </Stack>
  );
}

function SettingsForm({ saved }: { saved: AlertSettings }) {
  const update = useUpdateAlertSettings();
  const email = useQuery(emailSettingsQueryOptions);
  const [justSaved, setJustSaved] = useState(false);
  const form = useForm<AlertSettings>({
    mode: "controlled",
    initialValues: saved,
    validate: {
      recipients: (all) => {
        const wrong = all.find((r) => !EMAIL.test(r.trim()));
        if (wrong !== undefined) return `${wrong} is not an email address.`;
        return all.length > MAX_RECIPIENTS
          ? `Enter at most ${String(MAX_RECIPIENTS)} addresses.`
          : null;
      },
      history_days: (v) =>
        Number.isInteger(v) && v >= DAYS.min && v <= DAYS.max
          ? null
          : `Enter a number from ${String(DAYS.min)} to ${String(DAYS.max)}.`,
    },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });

  const submit = form.onSubmit((v) => {
    update.mutate(v, {
      onSuccess: (s) => {
        form.setInitialValues(s);
        form.setValues(s);
        setJustSaved(true);
      },
    });
  });

  return (
    <form onSubmit={submit} noValidate>
      <Stack gap="md">
        {update.isError && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {update.error.message}
          </Alert>
        )}
        {email.data?.enabled === false && (
          <Alert color="yellow" variant="light" icon={<IconAlertCircle aria-hidden />}>
            Outpost sends no email yet. Set it up under{" "}
            <Anchor size="sm" renderRoot={(props) => <Link to="/settings/general" {...props} />}>
              General
            </Anchor>
            , Email.
          </Alert>
        )}

        <Paper withBorder p="md">
          <Stack gap="sm">
            <Title order={2} size="h4">
              Email
            </Title>
            <Text size="sm" c="dimmed">
              One email when an alert opens, none when it closes. No more than 20 in 10 minutes:
              beyond that, one email says how many more opened. A policy can turn email off for its
              checks.
            </Text>
            <TagsInput
              label="Recipients"
              description="Press Enter after each address."
              placeholder={form.getValues().recipients.length === 0 ? "ops@example.com" : undefined}
              splitChars={[",", ";", " "]}
              acceptValueOnBlur
              key={form.key("recipients")}
              {...form.getInputProps("recipients")}
            />
            <Checkbox.Group
              label="Send Email For"
              key={form.key("severities")}
              {...form.getInputProps("severities")}
            >
              <Group gap="lg" mt="xs">
                <Checkbox value="critical" label="Critical" />
                <Checkbox value="warning" label="Warning" />
              </Group>
            </Checkbox.Group>
          </Stack>
        </Paper>

        <Paper withBorder p="md">
          <Stack gap="sm">
            <Title order={2} size="h4">
              History
            </Title>
            <NumberInput
              label="Keep Measurements For"
              description={`Days, from ${String(DAYS.min)} to ${String(DAYS.max)}. Older ones are deleted.`}
              min={DAYS.min}
              max={DAYS.max}
              allowDecimal={false}
              allowNegative={false}
              clampBehavior="none"
              maw="16rem"
              key={form.key("history_days")}
              {...form.getInputProps("history_days")}
            />
          </Stack>
        </Paper>

        <Group gap="sm">
          <Button type="submit" loading={update.isPending} disabled={!form.isDirty()}>
            Save
          </Button>
          <Button
            variant="default"
            disabled={!form.isDirty() || update.isPending}
            onClick={() => {
              form.reset();
              update.reset();
            }}
          >
            Cancel
          </Button>
          {justSaved && (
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
