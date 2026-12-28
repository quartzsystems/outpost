// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Alert,
  Anchor,
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Modal,
  Paper,
  Stack,
  Switch,
  Tabs,
  Text,
  Textarea,
  TextInput,
  Title,
  Tooltip,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconCheck, IconPencil, IconPlus, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { SeverityDot } from "../alerts/Severity";
import { ApiProblem } from "../api/problem";
import { DataTable, type Column } from "../components/DataTable";
import { usePageTitle } from "../components/usePageTitle";
import { useCurrentPolicy } from "./currentPolicy";
import { CheckModal } from "./CheckModal";
import {
  assignmentsQueryOptions,
  useDeletePolicy,
  useSavePolicy,
  useSetDefaultPolicy,
  type CheckView,
  type PolicyView,
  type SavePolicy,
} from "./queries";
import { useCanEditPolicies } from "./useCanEditPolicies";
import { describeCheck, kindLabel } from "./words";

/** One policy: what it holds, and where it is assigned. */
export function PolicyPage() {
  const { data: policy, error } = useCurrentPolicy();
  usePageTitle(policy?.name ?? "Policy");
  if (policy !== undefined) return <Policy key={policy.id} policy={policy} />;
  if (error === null) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading policy" />
      </Center>
    );
  }
  const missing = error instanceof ApiProblem && error.status === 404;
  return (
    <Alert
      color={missing ? "yellow" : "red"}
      variant="light"
      icon={<IconAlertCircle aria-hidden />}
      maw="40rem"
    >
      {missing ? "There is no such policy." : `The policy could not be loaded. ${error.message}`}
    </Alert>
  );
}

function Policy({ policy }: { policy: PolicyView }) {
  const canEdit = useCanEditPolicies();
  const setDefault = useSetDefaultPolicy();
  const [deleting, setDeleting] = useState(false);
  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Group gap="sm" wrap="nowrap" miw={0}>
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {policy.name}
          </Title>
          {policy.is_default && <Badge variant="light">Default</Badge>}
        </Group>
        {canEdit && !policy.is_default && (
          <Group gap="sm">
            <Button
              variant="default"
              loading={setDefault.isPending}
              onClick={() => {
                setDefault.mutate(policy.id);
              }}
            >
              Make Default
            </Button>
            {!policy.is_built_in && (
              <Button
                variant="default"
                leftSection={<IconTrash aria-hidden size="1rem" />}
                onClick={() => {
                  setDeleting(true);
                }}
              >
                Delete
              </Button>
            )}
          </Group>
        )}
      </Group>
      {setDefault.isError && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {setDefault.error.message}
        </Alert>
      )}
      <Tabs defaultValue="settings">
        <Tabs.List>
          <Tabs.Tab value="settings">Settings</Tabs.Tab>
          <Tabs.Tab value="assignments">Assignments</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="settings" pt="md">
          <PolicyForm policy={policy} canEdit={canEdit} />
        </Tabs.Panel>
        <Tabs.Panel value="assignments" pt="md">
          <Assignments policy={policy} />
        </Tabs.Panel>
      </Tabs>
      <Modal
        opened={deleting}
        onClose={() => {
          setDeleting(false);
        }}
        title="Delete Policy"
        centered
      >
        {deleting && (
          <DeletePolicy
            policy={policy}
            onClose={() => {
              setDeleting(false);
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}

function DeletePolicy({ policy, onClose }: { policy: PolicyView; onClose: () => void }) {
  const remove = useDeletePolicy();
  const navigate = useNavigate();
  return (
    <Stack gap="md">
      {remove.isError && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {remove.error.message}
        </Alert>
      )}
      <Text size="sm">
        Delete the policy <strong>{policy.name}</strong>? One in use cannot be deleted.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(policy.id, {
              onSuccess: () => {
                void navigate({ to: "/policies" });
              },
            });
          }}
        >
          Delete
        </Button>
      </Group>
    </Stack>
  );
}

const valuesOf = (p: PolicyView): SavePolicy => ({
  name: p.name,
  description: p.description,
  monitoring: p.monitoring,
  remote_access: p.remote_access,
  patching: p.patching,
  scripts: p.scripts,
  terminal: p.terminal,
});

function PolicyForm({ policy, canEdit }: { policy: PolicyView; canEdit: boolean }) {
  const save = useSavePolicy();
  const [justSaved, setJustSaved] = useState(false);
  const [editing, setEditing] = useState<CheckView | "new" | null>(null);
  const form = useForm<SavePolicy>({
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
      { id: policy.id, body },
      {
        onSuccess: (p) => {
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
          {save.isError && (
            <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
              {save.error.message}
            </Alert>
          )}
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

          <Paper withBorder p="md" component="section" aria-label="Monitoring">
            <Stack gap="sm">
              <Group justify="space-between">
                <Title order={2} size="h4">
                  Monitoring
                </Title>
                {canEdit && (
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
                )}
              </Group>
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
            </Stack>
          </Paper>

          <Paper withBorder p="md" component="section" aria-label="Remote Access">
            <Stack gap="sm">
              <Title order={2} size="h4">
                Remote Access
              </Title>
              <Switch
                label="Allow remote access"
                description="Remote sessions arrive in a later release; devices already keep to this."
                disabled={!canEdit}
                key={form.key("remote_access")}
                {...form.getInputProps("remote_access", { type: "checkbox" })}
              />
            </Stack>
          </Paper>

          <Paper withBorder p="md" component="section" aria-label="Scripts">
            <Stack gap="sm">
              <Title order={2} size="h4">
                Scripts
              </Title>
              <Switch
                label="Run tasks"
                description="Off: devices refuse every task, started by hand or by a schedule."
                disabled={!canEdit}
                key={form.key("scripts")}
                {...form.getInputProps("scripts", { type: "checkbox" })}
              />
            </Stack>
          </Paper>

          <Paper withBorder p="md" component="section" aria-label="Terminal">
            <Stack gap="sm">
              <Title order={2} size="h4">
                Terminal
              </Title>
              <Switch
                label="Allow terminals"
                description="Off: devices open none, and those that are open end."
                disabled={!canEdit}
                key={form.key("terminal")}
                {...form.getInputProps("terminal", { type: "checkbox" })}
              />
            </Stack>
          </Paper>

          <Paper withBorder p="md" component="section" aria-label="Patching">
            <Stack gap="sm">
              <Title order={2} size="h4">
                Patching
              </Title>
              <Switch
                label="Keep devices patched"
                description="Patching arrives in a later release. Until then this is only remembered."
                disabled={!canEdit}
                key={form.key("patching")}
                {...form.getInputProps("patching", { type: "checkbox" })}
              />
            </Stack>
          </Paper>

          {canEdit && (
            <Group gap="sm">
              <Button type="submit" loading={save.isPending} disabled={!form.isDirty()}>
                Save
              </Button>
              <Button
                variant="default"
                disabled={!form.isDirty() || save.isPending}
                onClick={() => {
                  form.reset();
                  save.reset();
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

const TARGET = { company: "Company", site: "Site", device: "Device" } as const;

function Assignments({ policy }: { policy: PolicyView }) {
  const list = useQuery(assignmentsQueryOptions(policy.id));
  if (list.isPending) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading assignments" />
      </Center>
    );
  }
  if (list.isError) {
    return (
      <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
        The assignments could not be loaded. {list.error.message}
      </Alert>
    );
  }
  return (
    <Stack gap="md">
      {policy.is_default && (
        <Text size="sm" c="dimmed">
          This is the default: it also applies to every device with no assignment of its own, its
          site&rsquo;s or its company&rsquo;s.
        </Text>
      )}
      {list.data.length === 0 ? (
        <Text size="sm" c="dimmed">
          Not assigned to any company, site or device.
        </Text>
      ) : (
        <DataTable
          id="policy-assignments"
          label="Assignments"
          rows={list.data}
          rowKey={(a) => a.id}
          defaultSort={{ key: "company", direction: "asc" }}
          columns={[
            {
              key: "name",
              header: "Name",
              sortValue: (a) => a.name,
              render: (a) =>
                a.device_short_id === null ? (
                  a.name
                ) : (
                  <Anchor
                    size="sm"
                    renderRoot={(props) => (
                      <Link
                        to="/devices/$shortId"
                        params={{ shortId: String(a.device_short_id) }}
                        {...props}
                      />
                    )}
                  >
                    {a.name}
                  </Anchor>
                ),
            },
            {
              key: "target",
              header: "Level",
              width: "8rem",
              sortValue: (a) => a.target,
              render: (a) => TARGET[a.target],
            },
            {
              key: "company",
              header: "Company",
              sortValue: (a) => a.company_name,
              render: (a) => (
                <Anchor
                  size="sm"
                  renderRoot={(props) => (
                    <Link
                      to="/companies/$shortId/policies"
                      params={{ shortId: String(a.company_short_id) }}
                      {...props}
                    />
                  )}
                >
                  {a.company_name}
                </Anchor>
              ),
            },
          ]}
        />
      )}
    </Stack>
  );
}
