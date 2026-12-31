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
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconPlus, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import type { Schemas } from "../api/client";
import { DataTable, type Column } from "../components/DataTable";
import { PoliciesTabs } from "./PoliciesTabs";
import { newCommunicator } from "./communicatorWords";
import {
  copyIcon,
  policiesQueryOptions,
  useSavePolicy,
  type PolicyKind,
  type PolicyView,
} from "./queries";
import { newUpdateSettings } from "./updateWords";
import { useCanEditPolicies } from "./useCanEditPolicies";
import { newId, POLICY_KINDS, policyKindLabel } from "./words";

const KINDS = POLICY_KINDS.map(({ value, label }) => ({ value, label }));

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
    key: "type",
    header: "Type",
    width: "11rem",
    sortValue: (p) => policyKindLabel(p.kind),
    render: (p) => policyKindLabel(p.kind),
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

/** Every policy of every type, and the packages that hold each. */
export function PoliciesPage() {
  const canEdit = useCanEditPolicies();
  const policies = useQuery(policiesQueryOptions);
  const { kind } = route.useSearch();
  const navigate = route.useNavigate();
  const [search, setSearch] = useState("");
  const [creating, setCreating] = useState(false);
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const all = policies.data ?? [];
  const rows = all.filter(
    (p) =>
      (kind === undefined || p.kind === kind) &&
      words.every((w) => p.name.toLowerCase().includes(w)),
  );
  return (
    <PoliciesTabs tab="policies">
      <Group justify="space-between">
        <Group gap="sm">
          <TextInput
            aria-label="Search policies"
            placeholder="Search by name"
            leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
            w="22rem"
            value={search}
            onChange={(e) => {
              setSearch(e.currentTarget.value);
            }}
          />
          <Select
            aria-label="Type"
            placeholder="Any type"
            w="12rem"
            clearable
            data={KINDS}
            value={kind ?? null}
            onChange={(next) => {
              void navigate({ search: next === null ? {} : { kind: next }, replace: true });
            }}
          />
        </Group>
        {canEdit && (
          <Button
            leftSection={<IconPlus aria-hidden size="1rem" />}
            disabled={policies.data === undefined}
            onClick={() => {
              setCreating(true);
            }}
          >
            Add Policy
          </Button>
        )}
      </Group>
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
      {policies.data !== undefined && rows.length === 0 && (
        <Text size="sm" c="dimmed">
          No policies match.
        </Text>
      )}
      {rows.length > 0 && (
        <DataTable
          id="all-policies"
          label="Policies"
          columns={COLUMNS}
          rows={rows}
          rowKey={(p) => p.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <Modal
        opened={creating}
        onClose={() => {
          setCreating(false);
        }}
        title="Add Policy"
        centered
      >
        {creating && <AddPolicy policies={all} />}
      </Modal>
    </PoliciesTabs>
  );
}

/** Asks for the type first, then for what a policy of that type needs. */
function AddPolicy({ policies }: { policies: PolicyView[] }) {
  const [kind, setKind] = useState<PolicyKind | null>(null);
  return (
    <Stack gap="md">
      <Select
        label="Type"
        placeholder="Choose a type"
        description={POLICY_KINDS.find((k) => k.value === kind)?.about}
        inputWrapperOrder={["label", "input", "description", "error"]}
        data={KINDS}
        allowDeselect={false}
        data-autofocus
        value={kind}
        onChange={setKind}
      />
      {kind !== null && (
        <NewPolicy key={kind} kind={kind} policies={policies.filter((p) => p.kind === kind)} />
      )}
    </Stack>
  );
}

/** What a new policy says: a copy of another, or what is usual for its kind. */
function startWith(kind: PolicyKind, from: PolicyView | undefined): Schemas["PolicyContentView"] {
  if (kind === "communicator") {
    const { tray, sessions } = from?.kind === "communicator" ? from : newCommunicator();
    return { kind, tray, sessions };
  }
  if (kind !== "endpoint") {
    const updates =
      from !== undefined && from.kind !== "endpoint" && from.kind !== "communicator"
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

/** A new policy begins as a copy of another or, unless it is an Endpoint policy, with the usual settings. */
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
          const open = () =>
            void navigate({
              to: "/policies/$shortId",
              params: { shortId: String(p.short_id) },
            });
          // The page shows which icon it has got: one that could not be copied is seen there.
          if (from === undefined) open();
          else void copyIcon(from, p).then(open, open);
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
