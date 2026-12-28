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
  Tabs,
  Text,
  Textarea,
  TextInput,
  Title,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconPlus } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import type { Schemas } from "../api/client";
import { DataTable, type Column } from "../components/DataTable";
import { usePageTitle } from "../components/usePageTitle";
import {
  policiesQueryOptions,
  useSavePolicy,
  type PolicyKind,
  type PolicyView,
} from "./queries";
import { newUpdateSettings } from "./updateWords";
import { useCanEditPolicies } from "./useCanEditPolicies";
import { newId, POLICY_KINDS } from "./words";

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
  {
    key: "packages",
    header: "Packages",
    sortValue: (p) => p.packages.length,
    render: (p) => (
      <Text size="sm" truncate>
        {p.packages.map((k) => k.name).join(", ")}
      </Text>
    ),
  },
];

const route = getRouteApi("/_app/policies/");

/** Every policy, by kind, and the packages that hold each. */
export function PoliciesPage() {
  usePageTitle("Policies");
  const canEdit = useCanEditPolicies();
  const policies = useQuery(policiesQueryOptions);
  const { kind = "endpoint" } = route.useSearch();
  const navigate = route.useNavigate();
  const [creating, setCreating] = useState(false);
  const ofKind = (policies.data ?? []).filter((p) => p.kind === kind);
  const shown = POLICY_KINDS.find((k) => k.value === kind);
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
            Add
          </Button>
        )}
      </Group>
      <Tabs
        value={kind}
        onChange={(next) => {
          const found = POLICY_KINDS.find((k) => k.value === next)?.value;
          void navigate({
            search: found === undefined || found === "endpoint" ? {} : { kind: found },
          });
        }}
      >
        <Tabs.List>
          {POLICY_KINDS.map((k) => (
            <Tabs.Tab key={k.value} value={k.value}>
              {k.label}
            </Tabs.Tab>
          ))}
        </Tabs.List>
      </Tabs>
      <Text size="sm" c="dimmed">
        {shown?.about} A package holds one policy of each kind and is assigned to sites.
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
      {policies.data !== undefined && ofKind.length === 0 && (
        <Text size="sm">There are no {shown?.label} policies yet.</Text>
      )}
      {ofKind.length > 0 && (
        <DataTable
          id="policies"
          label={`${shown?.label ?? ""} Policies`}
          columns={COLUMNS}
          rows={ofKind}
          rowKey={(p) => p.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <Modal
        opened={creating}
        onClose={() => {
          setCreating(false);
        }}
        title={`Add ${shown?.label ?? ""} Policy`}
        centered
      >
        {creating && <NewPolicy kind={kind} policies={ofKind} />}
      </Modal>
    </Stack>
  );
}

/** What a new policy says: a copy of another, or what is usual for its kind. */
function startWith(kind: PolicyKind, from: PolicyView | undefined): Schemas["PolicyContentView"] {
  if (kind !== "endpoint") {
    const updates =
      from !== undefined && from.kind !== "endpoint"
        ? from.updates
        : newUpdateSettings(kind === "server_updates");
    return { kind, updates };
  }
  const copy = from?.kind === "endpoint" ? from : undefined;
  return {
    kind,
    monitoring: {
      email: copy?.monitoring.email ?? true,
      checks: (copy?.monitoring.checks ?? []).map((c) => ({ ...c, id: newId() })),
    },
    remote_access: copy?.remote_access ?? true,
    scripts: copy?.scripts ?? true,
    terminal: copy?.terminal ?? true,
  };
}

const USUAL = "usual";

/** A new policy begins as a copy of another, or an update policy with the usual settings. */
function NewPolicy({ kind, policies }: { kind: PolicyKind; policies: PolicyView[] }) {
  const create = useSavePolicy();
  const navigate = useNavigate();
  const form = useForm({
    mode: "controlled",
    initialValues: {
      name: "",
      description: "",
      copy: policies.find((p) => p.is_default)?.id ?? USUAL,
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
          ...startWith(kind, from),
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
          label="Start With"
          data={[
            ...(kind === "endpoint" ? [] : [{ value: USUAL, label: "The usual settings" }]),
            ...policies.map((p) => ({ value: p.id, label: p.name })),
          ]}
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
