// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Badge,
  Button,
  Group,
  Paper,
  Stack,
  Switch,
  Text,
  Textarea,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconPencil, IconPlus, IconTrash } from "@tabler/icons-react";
import { useState } from "react";
import { SeverityDot } from "../alerts/Severity";
import { DataTable, type Column } from "../components/DataTable";
import { CheckModal } from "./CheckModal";
import { SaveBar, SaveError, Section } from "./PolicyFields";
import { useSavePolicy, type CheckView, type EndpointPolicy } from "./queries";
import { describeCheck, kindLabel } from "./words";

type Values = Pick<
  EndpointPolicy,
  "name" | "description" | "monitoring" | "remote_access" | "scripts" | "terminal"
>;

const valuesOf = (p: EndpointPolicy): Values => ({
  name: p.name,
  description: p.description,
  monitoring: p.monitoring,
  remote_access: p.remote_access,
  scripts: p.scripts,
  terminal: p.terminal,
});

/** What an Endpoint policy says. */
export function EndpointPolicyForm({
  policy,
  canEdit,
}: {
  policy: EndpointPolicy;
  canEdit: boolean;
}) {
  const save = useSavePolicy();
  const [justSaved, setJustSaved] = useState(false);
  const [editing, setEditing] = useState<CheckView | "new" | null>(null);
  const form = useForm<Values>({
    mode: "controlled",
    initialValues: valuesOf(policy),
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });
  const { checks } = form.getValues().monitoring;
  const setChecks = (next: CheckView[]) => {
    form.setFieldValue("monitoring.checks", next);
  };

  const submit = form.onSubmit((body) => {
    save.mutate(
      { id: policy.id, body: { ...body, kind: "endpoint" } },
      {
        onSuccess: (p) => {
          if (p.kind !== "endpoint") return;
          form.setInitialValues(valuesOf(p));
          form.setValues(valuesOf(p));
          setJustSaved(true);
        },
      },
    );
  });

  const columns: Column<CheckView>[] = [
    {
      key: "severity",
      header: "Severity",
      headerContent: "",
      width: "2.5rem",
      resizable: false,
      render: (c) => <SeverityDot severity={c.severity} />,
    },
    {
      key: "name",
      header: "Name",
      render: (c) => (
        <Group gap="xs" wrap="nowrap">
          <Text size="sm" fw={500} truncate c={c.enabled ? undefined : "dimmed"}>
            {c.name}
          </Text>
          {!c.enabled && (
            <Badge variant="light" color="gray" size="sm" style={{ flex: "none" }}>
              Off
            </Badge>
          )}
        </Group>
      ),
    },
    {
      key: "kind",
      header: "Check",
      width: "8rem",
      render: (c) => kindLabel(c.kind),
    },
    { key: "when", header: "Fails When", render: describeCheck },
    ...(canEdit
      ? [
          {
            key: "actions",
            header: "Actions",
            align: "right" as const,
            width: "6rem",
            render: (c: CheckView) => (
              <Group gap={4} justify="flex-end" wrap="nowrap">
                <Tooltip label="Edit" openDelay={400}>
                  <ActionIcon
                    variant="subtle"
                    color="gray"
                    aria-label={`Edit ${c.name}`}
                    onClick={() => {
                      setEditing(c);
                    }}
                  >
                    <IconPencil aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                </Tooltip>
                <Tooltip label="Remove" openDelay={400}>
                  <ActionIcon
                    variant="subtle"
                    color="red"
                    aria-label={`Remove ${c.name}`}
                    onClick={() => {
                      setChecks(checks.filter((other) => other.id !== c.id));
                    }}
                  >
                    <IconTrash aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                </Tooltip>
              </Group>
            ),
          },
        ]
      : []),
  ];

  return (
    <>
      <form onSubmit={submit} noValidate>
        <Stack gap="md" maw="60rem">
          <SaveError error={save.error} />
          <Paper withBorder p="md">
            <Stack gap="sm">
              <TextInput
                label="Name"
                maxLength={100}
                readOnly={!canEdit}
                key={form.key("name")}
                {...form.getInputProps("name")}
              />
              <Textarea
                label="Description"
                autosize
                maxLength={500}
                readOnly={!canEdit}
                key={form.key("description")}
                {...form.getInputProps("description")}
              />
            </Stack>
          </Paper>

          <Section title="Monitoring" action={canEdit && (
                  <Button
                    variant="default"
                    size="xs"
                    leftSection={<IconPlus aria-hidden size="1rem" />}
                    onClick={() => {
                      setEditing("new");
                    }}
                  >
                    Add Check
                  </Button>
                )}>
              <Text size="sm" c="dimmed">
                A check that fails opens an alert; once it has passed for 2 minutes the alert
                closes.
              </Text>
              {checks.length === 0 ? (
                <Text size="sm">Nothing is checked.</Text>
              ) : (
                <DataTable
                  id="policy-checks"
                  label="Checks"
                  columns={columns}
                  rows={checks}
                  rowKey={(c) => c.id}
                />
              )}
              <Switch
                label="Email"
                description="Alerts of these checks may send email, as Settings, Alerts says."
                disabled={!canEdit}
                key={form.key("monitoring.email")}
                {...form.getInputProps("monitoring.email", {
                  type: "checkbox",
                })}
              />
            </Section>

          <Section title="Remote Access">
              <Switch
                label="Allow remote access"
                description="Remote sessions arrive in a later release; devices already keep to this."
                disabled={!canEdit}
                key={form.key("remote_access")}
                {...form.getInputProps("remote_access", { type: "checkbox" })}
              />
            </Section>

          <Section title="Scripts">
              <Switch
                label="Run tasks"
                description="Off: devices refuse every task, started by hand or by a schedule."
                disabled={!canEdit}
                key={form.key("scripts")}
                {...form.getInputProps("scripts", { type: "checkbox" })}
              />
            </Section>

          <Section title="Terminal">
              <Switch
                label="Allow terminals"
                description="Off: devices open none, and those that are open end."
                disabled={!canEdit}
                key={form.key("terminal")}
                {...form.getInputProps("terminal", { type: "checkbox" })}
              />
            </Section>

          {canEdit && (
            <SaveBar
              dirty={form.isDirty()}
              saving={save.isPending}
              saved={justSaved}
              onCancel={() => {
                form.reset();
                save.reset();
              }}
            />
          )}
        </Stack>
      </form>
      <CheckModal
        check={editing}
        onClose={() => {
          setEditing(null);
        }}
        onDone={(check) => {
          const known = checks.some((c) => c.id === check.id);
          setChecks(
            known ? checks.map((c) => (c.id === check.id ? check : c)) : [...checks, check],
          );
          setEditing(null);
        }}
      />
    </>
  );
}
