// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Modal,
  Stack,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconPlus } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import type { Schemas } from "../api/client";
import { DataTable, type Column } from "../components/DataTable";
import { PoliciesTabs } from "../policies/PoliciesTabs";
import { SaveError } from "../policies/PolicyFields";
import { PolicyLink } from "../policies/PolicyLink";
import { useCanEditPolicies } from "../policies/useCanEditPolicies";
import { PackageLink } from "./PackagePicker";
import { PolicySlots } from "./PolicySlots";
import { packagesQueryOptions, useSavePackage, type PackageView, type SavePackage } from "./queries";

function slot(
  key: string,
  header: string,
  empty: string,
  of: (p: PackageView) => Schemas["NamedView"] | null,
): Column<PackageView> {
  return {
    key,
    header,
    sortValue: (p) => of(p)?.name ?? "",
    render: (p) => {
      const policy = of(p);
      return policy === null ? (
        <Text size="sm" c="dimmed">
          {empty}
        </Text>
      ) : (
        <PolicyLink policy={policy} />
      );
    },
  };
}

const COLUMNS: Column<PackageView>[] = [
  {
    key: "name",
    header: "Name",
    sortValue: (p) => p.name,
    render: (p) => (
      <Group gap="xs" wrap="nowrap">
        <PackageLink of={p} />
        {p.is_default && (
          <Badge variant="light" size="sm" style={{ flex: "none" }}>
            Default
          </Badge>
        )}
      </Group>
    ),
  },
  slot("endpoint", "Endpoint Policy", "The default", (p) => p.endpoint_policy),
  slot("desktop", "Desktop Updates Policy", "None", (p) => p.desktop_policy),
  slot("server", "Server Updates Policy", "None", (p) => p.server_policy),
  slot("communicator", "Communicator Policy", "None", (p) => p.communicator_policy),
  {
    key: "sites",
    header: "Sites",
    width: "7rem",
    sortValue: (p) => p.sites,
    render: (p) => p.sites,
  },
];

/** Every package: its policies, and how many sites have it. */
export function PackagesPage() {
  const canEdit = useCanEditPolicies();
  const packages = useQuery(packagesQueryOptions);
  const [creating, setCreating] = useState(false);
  return (
    <PoliciesTabs tab="packages">
      <Group justify="space-between" wrap="nowrap" align="flex-start">
        <Text size="sm" c="dimmed">
          A package holds a policy of each kind. Every site has one: its own, or the default. Its
          devices take their policies from there.
        </Text>
        {canEdit && (
          <Button
            style={{ flex: "none" }}
            leftSection={<IconPlus aria-hidden size="1rem" />}
            onClick={() => {
              setCreating(true);
            }}
          >
            Add
          </Button>
        )}
      </Group>
      {packages.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading packages" />
        </Center>
      )}
      <SaveError error={packages.error} />
      {packages.data !== undefined && (
        <DataTable
          id="packages"
          label="Packages"
          columns={COLUMNS}
          rows={packages.data}
          rowKey={(p) => p.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <Modal
        opened={creating}
        onClose={() => {
          setCreating(false);
        }}
        title="Add Package"
        centered
      >
        {creating && <NewPackage />}
      </Modal>
    </PoliciesTabs>
  );
}

function NewPackage() {
  const create = useSavePackage();
  const navigate = useNavigate();
  const form = useForm<SavePackage>({
    mode: "controlled",
    initialValues: {
      name: "",
      description: "",
      endpoint_policy_id: null,
      desktop_policy_id: null,
      server_policy_id: null,
      communicator_policy_id: null,
    },
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
  });
  const submit = form.onSubmit((body) => {
    create.mutate(
      { body },
      {
        onSuccess: (p) => {
          void navigate({ to: "/policies/packages/$shortId", params: { shortId: String(p.short_id) } });
        },
      },
    );
  });
  return (
    <form onSubmit={submit} noValidate>
      <Stack gap="md">
        <SaveError error={create.error} />
        <TextInput label="Name" maxLength={100} data-autofocus {...form.getInputProps("name")} />
        <Textarea
          label="Description"
          autosize
          maxLength={500}
          {...form.getInputProps("description")}
        />
        <PolicySlots
          value={form.getValues()}
          onChange={(key, policy) => {
            form.setFieldValue(key, policy);
          }}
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
