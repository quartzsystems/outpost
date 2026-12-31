// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Modal,
  Stack,
  Tabs,
  Text,
  Title,
} from "@mantine/core";
import { IconAlertCircle, IconTrash } from "@tabler/icons-react";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { ApiProblem } from "../api/problem";
import { usePageTitle } from "../components/usePageTitle";
import { PackageLink } from "../packages/PackagePicker";
import { CommunicatorPolicyForm } from "./CommunicatorPolicyForm";
import { useCurrentPolicy } from "./currentPolicy";
import { EndpointPolicyForm } from "./EndpointPolicyForm";
import { useDeletePolicy, useSetDefaultPolicy, type PolicyView } from "./queries";
import { UpdatePolicyForm } from "./UpdatePolicyForm";
import { useCanEditPolicies } from "./useCanEditPolicies";
import { policyKindLabel } from "./words";

/** One policy: what it holds, and the packages that hold it. */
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
          <Badge variant="light" color="gray">
            {policyKindLabel(policy.kind)}
          </Badge>
          {policy.is_default && <Badge variant="light">Default</Badge>}
        </Group>
        {canEdit && !policy.is_default && (
          <Group gap="sm">
            {policy.kind === "endpoint" && (
            <Button
              variant="default"
              loading={setDefault.isPending}
              onClick={() => {
                setDefault.mutate(policy.id);
              }}
            >
              Make Default
            </Button>
            )}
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
          <Tabs.Tab value="packages">Packages</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="settings" pt="md">
          {policy.kind === "endpoint" ? (
            <EndpointPolicyForm policy={policy} canEdit={canEdit} />
          ) : policy.kind === "communicator" ? (
            <CommunicatorPolicyForm policy={policy} canEdit={canEdit} />
          ) : (
            <UpdatePolicyForm policy={policy} canEdit={canEdit} />
          )}
        </Tabs.Panel>
        <Tabs.Panel value="packages" pt="md">
          <Packages policy={policy} />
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

/** The packages that hold the policy. */
function Packages({ policy }: { policy: PolicyView }) {
  return (
    <Stack gap="xs">
      {policy.is_default && (
        <Text size="sm" c="dimmed">
          This is the default: it also applies wherever a package names no Endpoint policy.
        </Text>
      )}
      {policy.packages.length === 0 ? (
        <Text size="sm" c="dimmed">
          No package holds this policy.
        </Text>
      ) : (
        policy.packages.map((p) => (
          <div key={p.id}>
            <PackageLink of={p} />
          </div>
        ))
      )}
    </Stack>
  );
}
