// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Select, Stack, Switch, Table, Text, Textarea, TextInput } from "@mantine/core";
import { useForm } from "@mantine/form";
import { useState } from "react";
import { SaveBar, SaveError, Section } from "./PolicyFields";
import {
  useSavePolicy,
  type UpdatePolicy,
  type UpdateRule,
  type UpdateSchedule,
  type UpdateSettings,
} from "./queries";
import { UpdateScheduleModal } from "./UpdateScheduleModal";
import { classificationLabel, CLASSIFICATIONS, MODES, updateScheduleText } from "./updateWords";

interface Values {
  name: string;
  description: string;
  updates: UpdateSettings;
}

const valuesOf = (p: UpdatePolicy): Values => ({
  name: p.name,
  description: p.description,
  updates: p.updates,
});

/** The schedule being changed, and where it goes. */
interface Editing {
  title: string;
  schedule: UpdateSchedule;
  apply: (schedule: UpdateSchedule) => void;
}

const SYSTEM = [
  {
    key: "user_can_check",
    label: "User Can Check for Updates",
    about:
      "On: the person at the device uses the Windows Update page as usual. Off: they can neither look for updates nor start them.",
  },
  {
    key: "auto_update",
    label: "Auto Update",
    about:
      "On: Windows may also download and install updates by itself. Off: it installs none by itself.",
  },
  {
    key: "auto_reboot",
    label: "Auto Reboot",
    about:
      "On: Windows may restart by itself to finish updates. Off: only the Reboot schedule below restarts the device.",
  },
] as const;

const SCHEDULES = [
  { key: "download", label: "Download", about: "Fetches what the next install needs." },
  {
    key: "install",
    label: "Install",
    about: "Installs what is downloaded, set to Deploy and not excluded.",
  },
  { key: "reboot", label: "Reboot", about: "Restarts if an installed update waits for it." },
] as const;

/** What an update policy says. */
export function UpdatePolicyForm({ policy, canEdit }: { policy: UpdatePolicy; canEdit: boolean }) {
  const save = useSavePolicy();
  const [justSaved, setJustSaved] = useState(false);
  const [editing, setEditing] = useState<Editing | null>(null);
  const form = useForm<Values>({
    mode: "controlled",
    initialValues: valuesOf(policy),
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });
  const { updates } = form.getValues();
  const disabled = !canEdit || !updates.automation;

  const setRule = (rule: UpdateRule) => {
    form.setFieldValue(
      "updates.rules",
      updates.rules.map((r) => (r.classification === rule.classification ? rule : r)),
    );
  };
  const scheduleOf = (key: (typeof SCHEDULES)[number]["key"]) =>
    key === "reboot" ? updates.reboot.schedule : updates[key];

  const submit = form.onSubmit(({ updates: settings, ...rest }) => {
    save.mutate(
      { id: policy.id, body: { ...rest, kind: policy.kind, updates: settings } },
      {
        onSuccess: (p) => {
          if (p.kind === "endpoint" || p.kind === "communicator") return;
          form.setInitialValues(valuesOf(p));
          form.setValues(valuesOf(p));
          setJustSaved(true);
        },
      },
    );
  });

  return (
    <>
      <form onSubmit={submit} noValidate>
        <Stack gap="md" maw="60rem">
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
            <Switch
              label="Enable Update Automation"
              description="On: Outpost keeps the devices up to date, and Windows does so by itself only as said below. Off: Outpost does nothing to updates and puts back every setting of Windows it changed."
              disabled={!canEdit}
              key={form.key("updates.automation")}
              {...form.getInputProps("updates.automation", { type: "checkbox" })}
            />
          </Section>

          <Section title="System Configuration" dimmed={!updates.automation}>
            {SYSTEM.map((s) => (
              <Switch
                key={form.key(`updates.system.${s.key}`)}
                label={s.label}
                description={s.about}
                disabled={disabled}
                {...form.getInputProps(`updates.system.${s.key}`, { type: "checkbox" })}
              />
            ))}
          </Section>

          <Section title="Update Classification" dimmed={!updates.automation}>
            <Text size="sm" c="dimmed">
              Do Not Deploy ignores such updates. Assessment Only lists them and leaves installing
              to a person. Deploy installs them on a schedule.
            </Text>
            <Table.ScrollContainer minWidth="40rem">
              <Table aria-label="Update Classification" verticalSpacing="xs">
                <Table.Thead>
                  <Table.Tr>
                    <Table.Th>Classification</Table.Th>
                    <Table.Th w="12rem">Mode</Table.Th>
                    <Table.Th>Schedule</Table.Th>
                  </Table.Tr>
                </Table.Thead>
                <Table.Tbody>
                  {updates.rules.map((rule) => (
                    <Table.Tr key={rule.classification}>
                      <Table.Td>
                        <Text size="sm">{classificationLabel(rule.classification)}</Text>
                        <Text size="xs" c="dimmed">
                          {CLASSIFICATIONS.find((c) => c.value === rule.classification)?.about}
                        </Text>
                      </Table.Td>
                      <Table.Td>
                        <Select
                          size="xs"
                          aria-label={`Mode of ${classificationLabel(rule.classification)}`}
                          data={MODES}
                          allowDeselect={false}
                          disabled={disabled}
                          value={rule.mode}
                          onChange={(mode) => {
                            if (mode !== null) setRule({ ...rule, mode });
                          }}
                        />
                      </Table.Td>
                      <Table.Td>
                        {rule.mode === "deploy" && (
                          <RuleSchedule
                            rule={rule}
                            install={updates.install}
                            disabled={disabled}
                            onChange={setRule}
                            onEdit={setEditing}
                          />
                        )}
                      </Table.Td>
                    </Table.Tr>
                  ))}
                </Table.Tbody>
              </Table>
            </Table.ScrollContainer>
          </Section>

          <Section title="Schedule" dimmed={!updates.automation}>
            <Text size="sm" c="dimmed">
              In each device&rsquo;s local time.
            </Text>
            {SCHEDULES.map((s) => (
              <Group key={s.key} justify="space-between" wrap="nowrap">
                <Stack gap={0}>
                  <Text size="sm" fw={500}>
                    {s.label}
                  </Text>
                  <Text size="sm">{updateScheduleText(scheduleOf(s.key))}</Text>
                  <Text size="xs" c="dimmed">
                    {s.about}
                  </Text>
                </Stack>
                {canEdit && (
                  <Button
                    variant="default"
                    size="xs"
                    disabled={disabled}
                    aria-label={`Change ${s.label}`}
                    onClick={() => {
                      setEditing({
                        title: `${s.label} Schedule`,
                        schedule: scheduleOf(s.key),
                        apply: (schedule) => {
                          form.setFieldValue(
                            s.key === "reboot" ? "updates.reboot.schedule" : `updates.${s.key}`,
                            schedule,
                          );
                        },
                      });
                    }}
                  >
                    Change
                  </Button>
                )}
              </Group>
            ))}
            <Switch
              label="Skip while someone is signed in"
              description="The restart then waits for the next time."
              disabled={disabled}
              key={form.key("updates.reboot.skip_while_signed_in")}
              {...form.getInputProps("updates.reboot.skip_while_signed_in", { type: "checkbox" })}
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
      <UpdateScheduleModal
        title={editing?.title ?? ""}
        schedule={editing?.schedule ?? null}
        onClose={() => {
          setEditing(null);
        }}
        onDone={(schedule) => {
          editing?.apply(schedule);
          setEditing(null);
        }}
      />
    </>
  );
}

/** The schedule a classification on Deploy follows: the policy's Install one, or its own. */
function RuleSchedule({
  rule,
  install,
  disabled,
  onChange,
  onEdit,
}: {
  rule: UpdateRule;
  install: UpdateSchedule;
  disabled: boolean;
  onChange: (rule: UpdateRule) => void;
  onEdit: (editing: Editing) => void;
}) {
  const label = classificationLabel(rule.classification);
  const own = rule.schedule;
  return (
    <Group gap="xs">
      {rule.classification !== "feature_updates" && (
        <Select
          size="xs"
          w="11rem"
          aria-label={`Schedule of ${label}`}
          data={[
            { value: "install", label: "Install schedule" },
            { value: "own", label: "Its own schedule" },
          ]}
          allowDeselect={false}
          disabled={disabled}
          value={own === null ? "install" : "own"}
          onChange={(v) => {
            onChange({ ...rule, schedule: v === "own" ? install : null });
          }}
        />
      )}
      {own !== null && (
        <Button
          variant="default"
          size="xs"
          disabled={disabled}
          aria-label={`Change the schedule of ${label}`}
          onClick={() => {
            onEdit({
              title: `Schedule of ${label}`,
              schedule: own,
              apply: (schedule) => {
                onChange({ ...rule, schedule });
              },
            });
          }}
        >
          {updateScheduleText(own)}
        </Button>
      )}
    </Group>
  );
}
