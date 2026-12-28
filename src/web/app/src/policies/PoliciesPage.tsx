// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Anchor,
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Modal,
  Select,
  Stack,
  Text,
  Textarea,
  TextInput,
  Title,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconPlus } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { DataTable, type Column } from "../components/DataTable";
import { usePageTitle } from "../components/usePageTitle";
import { policiesQueryOptions, useSavePolicy, type PolicyView } from "./queries";
import { useCanEditPolicies } from "./useCanEditPolicies";
import { newId } from "./words";

const COLUMNS: Column<PolicyView>[] = [
  {
    key: "name",
    header: "Name",
    sortValue: (p) => p.name,
    render: (p) => (
      <Group gap="xs" wrap="nowrap">
        <Anchor
          size="sm"
          fw={500}
          c="inherit"
          truncate
          renderRoot={(props) => (
            <Link to="/policies/$shortId" params={{ shortId: String(p.short_id) }} {...props} />
          )}
        >
          {p.name}
        </Anchor>
        {p.is_default && (
          <Badge variant="light" size="sm" style={{ flex: "none" }}>
            Default
          </Badge>
        )}
      </Group>
    ),
  },
  {
    key: "description",
    header: "Description",
    sortValue: (p) => p.description,
    render: (p) => (
      <Text size="sm" c="dimmed" truncate title={p.description}>
        {p.description}
      </Text>
    ),
  },
  ...(["companies", "sites", "devices"] as const).map((key): Column<PolicyView> => ({
    key,
    header: { companies: "Companies", sites: "Sites", devices: "Devices" }[key],
    width: "8rem",
    sortValue: (p) => p.usage[key],
    render: (p) => p.usage[key],
  })),
];

/** Every policy, and how much uses each. */
export function PoliciesPage() {
  usePageTitle("Policies");
  const canEdit = useCanEditPolicies();
  const policies = useQuery(policiesQueryOptions);
  const [creating, setCreating] = useState(false);
  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Title order={1}>Policies</Title>
        {canEdit && (
          <Button
            leftSection={<IconPlus aria-hidden size="1rem" />}
            disabled={policies.data === undefined}
            onClick={() => {
              setCreating(true);
            }}
          >
            New Policy
          </Button>
        )}
      </Group>
      <Text size="sm" c="dimmed">
        What Outpost checks on a device and which features it has. A device has one policy, the
        nearest: its own, else its site&rsquo;s, else its company&rsquo;s, else the default.
      </Text>
      {policies.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading policies" />
        </Center>
      )}
      {policies.isError && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The policies could not be loaded. {policies.error.message}
        </Alert>
      )}
      {policies.data !== undefined && (
        <DataTable
          id="policies"
          label="Policies"
          columns={COLUMNS}
          rows={policies.data}
          rowKey={(p) => p.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <Modal
        opened={creating}
        onClose={() => {
          setCreating(false);
        }}
        title="New Policy"
        centered
      >
        {creating && <NewPolicy policies={policies.data ?? []} />}
      </Modal>
    </Stack>
  );
}

/** A new policy begins as a copy of another. */
function NewPolicy({ policies }: { policies: PolicyView[] }) {
  const create = useSavePolicy();
  const navigate = useNavigate();
  const form = useForm({
    mode: "controlled",
    initialValues: {
      name: "",
      description: "",
      copy: policies.find((p) => p.is_default)?.id ?? "",
    },
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
  });
  const submit = form.onSubmit(({ name, description, copy }) => {
    const from = policies.find((p) => p.id === copy);
    create.mutate(
      {
        body: {
          name: name.trim(),
          description: description.trim(),
          monitoring: {
            email: from?.monitoring.email ?? true,
            checks: (from?.monitoring.checks ?? []).map((c) => ({
              ...c,
              id: newId(),
            })),
          },
          remote_access: from?.remote_access ?? true,
          patching: from?.patching ?? false,
          scripts: from?.scripts ?? true,
          terminal: from?.terminal ?? true,
        },
      },
      {
        onSuccess: (p) => {
          void navigate({
            to: "/policies/$shortId",
            params: { shortId: String(p.short_id) },
          });
        },
      },
    );
  });
  return (
    <form onSubmit={submit} noValidate>
      <Stack gap="md">
        {create.isError && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {create.error.message}
          </Alert>
        )}
        <TextInput
          label="Name"
          maxLength={100}
          data-autofocus
          key={form.key("name")}
          {...form.getInputProps("name")}
        />
        <Textarea
          label="Description"
          autosize
          maxLength={500}
          key={form.key("description")}
          {...form.getInputProps("description")}
        />
        <Select
          label="Start With a Copy Of"
          data={policies.map((p) => ({ value: p.id, label: p.name }))}
          allowDeselect={false}
          key={form.key("copy")}
          {...form.getInputProps("copy")}
        />
        <Group justify="flex-end">
          <Button type="submit" loading={create.isPending}>
            Create
          </Button>
        </Group>
      </Stack>
    </form>
  );
}
