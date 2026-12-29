// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Button, Group, Modal, Stack, Text, Title } from "@mantine/core";
import { IconPlus, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { dateTime } from "../devices/words";
import { selectColumn } from "../patching/columns";
import { SaveError } from "../policies/PolicyFields";
import { ExclusionModal } from "./ExclusionModal";
import { exclusionsQueryOptions, useDeleteExclusions, type Exclusion } from "./queries";

/** Updates that no policy installs, and where. */
export function ExclusionsPage() {
  usePageTitle("Exclusions");
  const canManage = useCan("patching.manage");
  const list = useQuery(exclusionsQueryOptions);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [editing, setEditing] = useState<Exclusion | "new" | null>(null);
  const [deleting, setDeleting] = useState<readonly Exclusion[]>([]);
  const rows = list.data ?? [];
  const chosen = rows.filter((x) => x.can_manage && selected.has(x.id));
  const columns: Column<Exclusion>[] = [
    selectColumn<Exclusion>({
      rows,
      rowKey: (x) => x.id,
      name: (x) => x.name,
      can: (x) => x.can_manage,
      selected,
      onChange: setSelected,
    }),
    {
      key: "name",
      header: "Name",
      sortValue: (x) => x.name,
      render: (x) => (
        <Anchor
          component="button"
          type="button"
          size="sm"
          onClick={() => {
            setEditing(x);
          }}
        >
          {x.name}
        </Anchor>
      ),
    },
    {
      key: "created_by",
      header: "Created By",
      sortValue: (x) => x.created_by.name,
      render: (x) => x.created_by.name,
    },
    {
      key: "created_at",
      header: "Date Created",
      sortValue: (x) => x.created_at,
      render: (x) => dateTime(x.created_at),
    },
  ];
  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Title order={1}>Exclusions</Title>
        {canManage && (
          <Group gap="sm">
            <Button
              variant="default"
              leftSection={<IconTrash aria-hidden size="1rem" />}
              disabled={chosen.length === 0}
              onClick={() => {
                setDeleting(chosen);
              }}
            >
              Delete
            </Button>
            <Button
              leftSection={<IconPlus aria-hidden size="1rem" />}
              onClick={() => {
                setEditing("new");
              }}
            >
              Add
            </Button>
          </Group>
        )}
      </Group>
      {list.data === undefined ? (
        <Pending what="The exclusions" error={list.error} />
      ) : rows.length === 0 ? (
        <Text size="sm" c="dimmed">
          No exclusions yet. An exclusion keeps updates from being installed by a policy.
        </Text>
      ) : (
        <DataTable
          id="exclusions"
          label="Exclusions"
          columns={columns}
          rows={rows}
          rowKey={(x) => x.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <ExclusionModal
        of={editing}
        onClose={() => {
          setEditing(null);
        }}
      />
      <Modal
        opened={deleting.length > 0}
        onClose={() => {
          setDeleting([]);
        }}
        title={deleting.length > 1 ? "Delete Exclusions" : "Delete Exclusion"}
        centered
      >
        {deleting.length > 0 && (
          <AskDelete
            exclusions={deleting}
            onClose={() => {
              setDeleting([]);
            }}
          />
        )}
      </Modal>
    </Stack>
  );
}

function AskDelete({
  exclusions,
  onClose,
}: {
  exclusions: readonly Exclusion[];
  onClose: () => void;
}) {
  const remove = useDeleteExclusions();
  return (
    <Stack gap="md">
      <SaveError error={remove.error} />
      <Text size="sm">
        Delete <strong>{exclusions.map((x) => x.name).join(", ")}</strong>? Policies install these
        updates again.
      </Text>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose} data-autofocus>
          Cancel
        </Button>
        <Button
          color="red.8"
          loading={remove.isPending}
          onClick={() => {
            remove.mutate(
              exclusions.map((x) => x.id),
              { onSuccess: onClose },
            );
          }}
        >
          Delete
        </Button>
      </Group>
    </Stack>
  );
}
