// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Button,
  Grid,
  Group,
  NumberInput,
  Select,
  Stack,
  Switch,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconPlus, IconTrash } from "@tabler/icons-react";
import { useState } from "react";
import { CommunicatorPreview } from "./CommunicatorPreview";
import { addressError, ASK, MAX_LINKS, UNANSWERED } from "./communicatorWords";
import { SaveBar, SaveError, Section } from "./PolicyFields";
import { PolicyIconInput } from "./PolicyIconInput";
import { useSavePolicy, type CommunicatorPolicy } from "./queries";

type Values = Pick<CommunicatorPolicy, "name" | "description" | "tray" | "sessions">;

const valuesOf = (p: CommunicatorPolicy): Values => ({
  name: p.name,
  description: p.description,
  tray: p.tray,
  sessions: p.sessions,
});

const MENU = [
  {
    key: "about",
    label: "About This Device",
    about: "Its name, company and site, the agent's version, and whether it is connected.",
  },
  {
    key: "session_status",
    label: "Remote Session Status",
    about: "Whether somebody is connected, who, and since when.",
  },
] as const;

const NOTICES = [
  {
    key: "notify_start",
    label: "Notify When A Session Starts",
    about: "A short notice on the screen.",
  },
  {
    key: "show_who",
    label: "Show Who Is Connected",
    about: "On: the technician's name. Off: only “A technician”.",
  },
  {
    key: "banner",
    label: "Banner While Connected",
    about: "A small bar that stays on top for the whole session. It can be moved, not closed.",
  },
  {
    key: "may_end",
    label: "Person May End The Session",
    about: "Adds a button to the banner and to the tray menu.",
  },
  {
    key: "notify_end",
    label: "Notify When A Session Ends",
    about: "A short notice on the screen.",
  },
] as const;

/** What a Communicator policy says, and how that looks on a device. */
export function CommunicatorPolicyForm({
  policy,
  canEdit,
}: {
  policy: CommunicatorPolicy;
  canEdit: boolean;
}) {
  const save = useSavePolicy();
  const [justSaved, setJustSaved] = useState(false);
  const form = useForm<Values>({
    mode: "controlled",
    initialValues: valuesOf(policy),
    validate: {
      name: (v) => (v.trim() === "" ? "Enter a name." : null),
      tray: {
        name: (v) => (v.trim() === "" ? "Enter a name." : null),
        links: {
          label: (v) => (v.trim() === "" ? "Enter a label." : null),
          url: addressError,
        },
      },
    },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });
  const { tray, sessions } = form.getValues();
  const asks = sessions.ask !== "never";
  const submit = form.onSubmit((body) => {
    save.mutate(
      { id: policy.id, body: { ...body, kind: "communicator" } },
      {
        onSuccess: (p) => {
          if (p.kind !== "communicator") return;
          form.setInitialValues(valuesOf(p));
          form.setValues(valuesOf(p));
          setJustSaved(true);
        },
      },
    );
  });

  return (
    <Grid gap="lg">
      <Grid.Col span={{ base: 12, lg: 8 }}>
        <form onSubmit={submit} noValidate>
          <Stack gap="md">
            <SaveError error={save.error} />
            <Section title="General">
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
            </Section>

            <Section title="Tray Icon">
              <Switch
                label="Show Tray Icon"
                description="For everyone who signs in at the device. On Linux only where the desktop has a tray."
                disabled={!canEdit}
                key={form.key("tray.show")}
                {...form.getInputProps("tray.show", { type: "checkbox" })}
              />
              <TextInput
                label="Displayed Name"
                description="Also the title of the question before a session. {company} and {device} are replaced."
                maxLength={60}
                readOnly={!canEdit}
                key={form.key("tray.name")}
                {...form.getInputProps("tray.name")}
              />
              <PolicyIconInput policy={policy} canEdit={canEdit} />
            </Section>

            <Section title="Tray Menu" dimmed={!tray.show}>
              {MENU.map((m) => (
                <Switch
                  key={form.key(`tray.${m.key}`)}
                  label={m.label}
                  description={m.about}
                  disabled={!canEdit}
                  {...form.getInputProps(`tray.${m.key}`, { type: "checkbox" })}
                />
              ))}
              <Switch
                label="Contact"
                description="How to reach you: phone, e-mail, opening hours."
                disabled={!canEdit}
                key={form.key("tray.contact")}
                {...form.getInputProps("tray.contact", { type: "checkbox" })}
              />
              {tray.contact && (
                <Textarea
                  label="Contact Text"
                  autosize
                  minRows={3}
                  maxLength={500}
                  readOnly={!canEdit}
                  key={form.key("tray.contact_text")}
                  {...form.getInputProps("tray.contact_text")}
                />
              )}
              <Stack gap="xs">
                <Text size="sm" fw={500}>
                  Links
                </Text>
                {tray.links.map((_, i) => (
                  <Group key={i} gap="xs" align="flex-start" wrap="nowrap">
                    <TextInput
                      aria-label={`Label of link ${String(i + 1)}`}
                      placeholder="Label"
                      maxLength={60}
                      w="14rem"
                      readOnly={!canEdit}
                      {...form.getInputProps(`tray.links.${String(i)}.label`)}
                    />
                    <TextInput
                      aria-label={`Address of link ${String(i + 1)}`}
                      placeholder="https://"
                      maxLength={2000}
                      flex={1}
                      readOnly={!canEdit}
                      {...form.getInputProps(`tray.links.${String(i)}.url`)}
                    />
                    {canEdit && (
                      <ActionIcon
                        variant="subtle"
                        color="gray"
                        size="input-sm"
                        aria-label={`Remove link ${String(i + 1)}`}
                        onClick={() => {
                          form.removeListItem("tray.links", i);
                        }}
                      >
                        <IconTrash aria-hidden size="1rem" />
                      </ActionIcon>
                    )}
                  </Group>
                ))}
                {canEdit && tray.links.length < MAX_LINKS && (
                  <Group>
                    <Button
                      variant="default"
                      size="xs"
                      leftSection={<IconPlus aria-hidden size="1rem" />}
                      onClick={() => {
                        form.insertListItem("tray.links", { label: "", url: "https://" });
                      }}
                    >
                      Add Link
                    </Button>
                  </Group>
                )}
                <Text size="xs" c="dimmed">
                  Up to five. Each opens in the person&rsquo;s browser.
                </Text>
              </Stack>
            </Section>

            <Section title="Remote Sessions">
              <Select
                label="Ask For Permission"
                description={ASK.find((a) => a.value === sessions.ask)?.about}
                inputWrapperOrder={["label", "input", "description", "error"]}
                data={ASK.map(({ value, label }) => ({ value, label }))}
                allowDeselect={false}
                disabled={!canEdit}
                key={form.key("sessions.ask")}
                {...form.getInputProps("sessions.ask")}
              />
              <Group grow align="flex-start">
                <NumberInput
                  label="Wait For An Answer"
                  description="10 to 120 seconds"
                  suffix=" seconds"
                  min={10}
                  max={120}
                  clampBehavior="blur"
                  allowDecimal={false}
                  allowNegative={false}
                  disabled={!canEdit || !asks}
                  key={form.key("sessions.wait_seconds")}
                  value={sessions.wait_seconds}
                  onChange={(v) => {
                    form.setFieldValue("sessions.wait_seconds", Number(v));
                  }}
                />
                <Select
                  label="Without An Answer"
                  description="When the time is up"
                  data={UNANSWERED}
                  allowDeselect={false}
                  disabled={!canEdit || !asks}
                  key={form.key("sessions.unanswered")}
                  {...form.getInputProps("sessions.unanswered")}
                />
              </Group>
              <TextInput
                label="Message Shown With The Question"
                maxLength={200}
                readOnly={!canEdit}
                disabled={!asks}
                key={form.key("sessions.message")}
                {...form.getInputProps("sessions.message")}
              />
              {NOTICES.map((n) => (
                <Switch
                  key={form.key(`sessions.${n.key}`)}
                  label={n.label}
                  description={n.about}
                  disabled={!canEdit}
                  {...form.getInputProps(`sessions.${n.key}`, { type: "checkbox" })}
                />
              ))}
              <Text size="xs" c="dimmed">
                Terminals and tasks ask nothing and show nothing: this is about the screen.
              </Text>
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
      </Grid.Col>
      <Grid.Col span={{ base: 12, lg: 4 }}>
        <CommunicatorPreview tray={tray} sessions={sessions} iconUrl={policy.icon_url} />
      </Grid.Col>
    </Grid>
  );
}
