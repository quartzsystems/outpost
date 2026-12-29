// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Paper, Stack, Switch, Textarea, TextInput } from "@mantine/core";
import { useForm } from "@mantine/form";
import { useState } from "react";
import { SaveBar, SaveError, Section } from "./PolicyFields";
import { useSavePolicy, type EndpointPolicy } from "./queries";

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

/** What an Endpoint policy says. Its checks are kept as they are, and not shown. */
export function EndpointPolicyForm({
  policy,
  canEdit,
}: {
  policy: EndpointPolicy;
  canEdit: boolean;
}) {
  const save = useSavePolicy();
  const [justSaved, setJustSaved] = useState(false);
  const form = useForm<Values>({
    mode: "controlled",
    initialValues: valuesOf(policy),
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });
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

  return (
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
  );
}
