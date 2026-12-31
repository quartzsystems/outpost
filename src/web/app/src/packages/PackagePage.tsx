// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Badge,
  Button,
  Center,
  Checkbox,
  Group,
  Loader,
  Modal,
  Paper,
  Stack,
  Tabs,
  Text,
  Textarea,
  TextInput,
  Title,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import { IconAlertCircle, IconPlus, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { DataTable } from "../components/DataTable";
import { usePageTitle } from "../components/usePageTitle";
import { SaveBar, SaveError } from "../policies/PolicyFields";
import { useCanEditPolicies } from "../policies/useCanEditPolicies";
import { AssignSites } from "./AssignSites";
import { useCurrentPackage } from "./currentPackage";
import { PolicySlots } from "./PolicySlots";
import {
  sitePackagesQueryOptions,
  useAssignPackage,
  useDeletePackage,
  useSavePackage,
  useSetDefaultPackage,
  type PackageView,
  type SavePackage,
} from "./queries";

/** One package: its policies, and the sites that have it. */
export function PackagePage() {
  const { data: found, error } = useCurrentPackage();
  usePageTitle(found?.name ?? "Package");
  if (found !== undefined) return <Package key={found.id} of={found} />;
  if (error === null) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading package" />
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
      {missing ? "There is no such package." : `The package could not be loaded. ${error.message}`}
    </Alert>
  );
}

function Package({ of }: { of: PackageView }) {
  const canEdit = useCanEditPolicies();
  const setDefault = useSetDefaultPackage();
  const [deleting, setDeleting] = useState(false);
  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Group gap="sm" wrap="nowrap" miw={0}>
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {of.name}
          </Title>
          {of.is_default && <Badge variant="light">Default</Badge>}
        </Group>
        {canEdit && !of.is_default && (
          <Group gap="sm">
            <Button
              variant="default"
              loading={setDefault.isPending}
              onClick={() => {
                setDefault.mutate(of.id);
              }}
            >
              Make Default
            </Button>
            {!of.is_built_in && (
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
      <SaveError error={setDefault.error} />
      <Tabs defaultValue="policies">
        <Tabs.List>
          <Tabs.Tab value="policies">Policies</Tabs.Tab>
          <Tabs.Tab value="sites">Sites</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="policies" pt="md">
          <PackageForm of={of} canEdit={canEdit} />
        </Tabs.Panel>
        <Tabs.Panel value="sites" pt="md">
          <Sites of={of} />
        </Tabs.Panel>
      </Tabs>
      <Modal
        opened={deleting}
        onClose={() => {
          setDeleting(false);
        }}
        title="Delete Package"
        centered
      >
        {deleting && (
          <DeletePackage
            of={of}
            onClose={() => {
              setDeleting(false);
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}

const valuesOf = (p: PackageView): SavePackage => ({
  name: p.name,
  description: p.description,
  endpoint_policy_id: p.endpoint_policy?.id ?? null,
  desktop_policy_id: p.desktop_policy?.id ?? null,
  server_policy_id: p.server_policy?.id ?? null,
  communicator_policy_id: p.communicator_policy?.id ?? null,
});

function PackageForm({ of, canEdit }: { of: PackageView; canEdit: boolean }) {
  const save = useSavePackage();
  const [justSaved, setJustSaved] = useState(false);
  const form = useForm<SavePackage>({
    mode: "controlled",
    initialValues: valuesOf(of),
    validate: { name: (v) => (v.trim() === "" ? "Enter a name." : null) },
    onValuesChange: () => {
      setJustSaved(false);
    },
  });
  const submit = form.onSubmit((body) => {
    save.mutate(
      { id: of.id, body },
      {
        onSuccess: (p) => {
          form.setInitialValues(valuesOf(p));
          form.setValues(valuesOf(p));
          setJustSaved(true);
        },
      },
    );
  });
  return (
    <form onSubmit={submit} noValidate>
      <Stack gap="md" maw="40rem">
        <SaveError error={save.error} />
        <Paper withBorder p="md">
          <Stack gap="sm">
            <TextInput
              label="Name"
              maxLength={100}
              readOnly={!canEdit}
              {...form.getInputProps("name")}
            />
            <Textarea
              label="Description"
              autosize
              maxLength={500}
              readOnly={!canEdit}
              {...form.getInputProps("description")}
            />
            <PolicySlots
              value={form.getValues()}
              disabled={!canEdit}
              onChange={(key, policy) => {
                form.setFieldValue(key, policy);
              }}
            />
          </Stack>
        </Paper>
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

/** The sites that have the package, their own or as the default. */
function Sites({ of }: { of: PackageView }) {
  const canAssign = useCan("policies.manage");
  const sites = useQuery(sitePackagesQueryOptions());
  const release = useAssignPackage();
  const [assigning, setAssigning] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const rows = (sites.data ?? []).filter((s) => s.package.id === of.id);
  const own = rows.filter((s) => !s.is_default);
  const chosen = own.filter((s) => selected.has(s.site_id));
  const toggle = (id: string) => {
    const next = new Set(selected);
    if (!next.delete(id)) next.add(id);
    setSelected(next);
  };
  return (
    <Stack gap="md">
      {canAssign && (
        <Group gap="sm">
          <Button
            leftSection={<IconPlus aria-hidden size="1rem" />}
            onClick={() => {
              setAssigning(true);
            }}
          >
            Assign Sites
          </Button>
          <Button
            variant="default"
            disabled={chosen.length === 0}
            loading={release.isPending}
            onClick={() => {
              release.mutate({ sites: chosen.map((s) => s.site_id), package: null });
            }}
          >
            Use Default
          </Button>
        </Group>
      )}
      <SaveError error={sites.error ?? release.error} />
      {sites.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading sites" />
        </Center>
      )}
      {sites.data !== undefined && rows.length === 0 && (
        <Text size="sm" c="dimmed">
          No site you can access has this package.
        </Text>
      )}
      {rows.length > 0 && (
        <DataTable
          id="package-sites"
          label="Sites"
          rows={rows}
          rowKey={(s) => s.site_id}
          columns={[
            ...(canAssign
              ? [
                  {
                    key: "select",
                    header: "Select",
                    headerContent: "",
                    width: "2.75rem",
                    resizable: false,
                    render: (s: (typeof rows)[number]) => (
                      <Checkbox
                        size="xs"
                        aria-label={`Select ${s.site_name}`}
                        disabled={s.is_default}
                        checked={selected.has(s.site_id)}
                        onChange={() => {
                          toggle(s.site_id);
                        }}
                      />
                    ),
                  },
                ]
              : []),
            { key: "site", header: "Site", sortValue: (s) => s.site_name, render: (s) => s.site_name },
            {
              key: "company",
              header: "Company",
              sortValue: (s) => s.company_name,
              render: (s) => s.company_name,
            },
            {
              key: "how",
              header: "Assigned",
              sortValue: (s) => (s.is_default ? 1 : 0),
              render: (s) => (s.is_default ? "As the default" : "To this site"),
            },
          ]}
        />
      )}
      <AssignSites
        of={assigning ? of : null}
        onClose={() => {
          setAssigning(false);
        }}
      />
    </Stack>
  );
}

function DeletePackage({ of, onClose }: { of: PackageView; onClose: () => void }) {
  const remove = useDeletePackage();
  const navigate = useNavigate();
  return (
    <Stack gap="md">
      <SaveError error={remove.error} />
      <Text size="sm">
        Delete the package <strong>{of.name}</strong>? One in use at a site cannot be deleted.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(of.id, {
              onSuccess: () => {
                void navigate({ to: "/policies/packages" });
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
