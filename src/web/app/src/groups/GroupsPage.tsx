// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Center,
  Checkbox,
  Group,
  Loader,
  Menu,
  Select,
  Stack,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { IconChevronDown, IconPlus, IconSearch, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useAllCompanies } from "../auth/guards";
import { Counts } from "../components/Counts";
import { DataTable, type Column } from "../components/DataTable";
import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { dateTime } from "../devices/words";
import { SaveError } from "../policies/PolicyFields";
import { DeleteGroups } from "./DeleteGroups";
import { GroupLink } from "./GroupLink";
import { GroupModal, type GroupModalOf } from "./GroupModal";
import { groupsQueryOptions, useCanManageGroups, type DeviceGroup } from "./queries";
import { GROUP_KIND, GROUP_SCOPE, scopeText } from "./words";

const COLUMNS: Column<DeviceGroup>[] = [
  { key: "name", header: "Name", sortValue: (g) => g.name, render: (g) => <GroupLink of={g} /> },
  {
    key: "type",
    header: "Type",
    width: "7rem",
    sortValue: (g) => g.kind,
    render: (g) => GROUP_KIND[g.kind],
  },
  { key: "scope", header: "Scope", sortValue: scopeText, render: scopeText },
  {
    key: "devices",
    header: "Devices",
    width: "7rem",
    sortValue: (g) => g.devices,
    render: (g) => g.devices,
  },
  {
    key: "created_by",
    header: "Created By",
    sortValue: (g) => g.created_by.name,
    render: (g) => g.created_by.name,
  },
  {
    key: "created_at",
    header: "Date Created",
    sortValue: (g) => g.created_at,
    render: (g) => dateTime(g.created_at),
  },
];

/** Every group of devices whose scope the user can access. */
export function GroupsPage() {
  usePageTitle("Groups");
  useDeviceEvents();
  const navigate = useNavigate();
  const canManage = useCanManageGroups();
  const everywhere = useAllCompanies();
  const groups = useQuery(groupsQueryOptions);
  const [search, setSearch] = useState("");
  const [kind, setKind] = useState<DeviceGroup["kind"] | null>(null);
  const [scope, setScope] = useState<DeviceGroup["scope"]["kind"] | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [adding, setAdding] = useState<GroupModalOf | null>(null);
  const [deleting, setDeleting] = useState<readonly DeviceGroup[]>([]);

  const words = search.toLowerCase().split(/\s+/);
  const all = groups.data ?? [];
  const rows = all.filter(
    (g) =>
      (kind === null || g.kind === kind) &&
      (scope === null || g.scope.kind === scope) &&
      words.every((w) => `${g.name} ${g.description}`.toLowerCase().includes(w)),
  );
  const changeable = (g: DeviceGroup) => g.scope.kind !== "all" || everywhere;
  const chosen = rows.filter((g) => selected.has(g.id) && changeable(g));
  const select: Column<DeviceGroup> = {
    key: "select",
    header: "Select",
    headerContent: "",
    width: "2.75rem",
    resizable: false,
    render: (g) => (
      <Checkbox
        size="xs"
        aria-label={`Select ${g.name}`}
        disabled={!changeable(g)}
        checked={selected.has(g.id) && changeable(g)}
        onChange={() => {
          const next = new Set(selected);
          if (!next.delete(g.id)) next.add(g.id);
          setSelected(next);
        }}
      />
    ),
  };
  return (
    <Stack gap="md">
      <Group justify="space-between">
        <Group gap="lg">
          <Title order={1}>Groups</Title>
          <Counts
            total={all.length}
            filtered={rows.length === all.length ? 0 : rows.length}
            selected={chosen.length}
          />
        </Group>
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
            <Menu position="bottom-end">
              <Menu.Target>
                <Button
                  leftSection={<IconPlus aria-hidden size="1rem" />}
                  rightSection={<IconChevronDown aria-hidden size="1rem" />}
                >
                  Add
                </Button>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Item
                  onClick={() => {
                    setAdding("static");
                  }}
                >
                  Static Group
                </Menu.Item>
                <Menu.Item
                  onClick={() => {
                    setAdding("dynamic");
                  }}
                >
                  Dynamic Group
                </Menu.Item>
              </Menu.Dropdown>
            </Menu>
          </Group>
        )}
      </Group>
      <Group gap="sm">
        <TextInput
          aria-label="Search groups"
          placeholder="Search by name or description"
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
          w="10rem"
          clearable
          data={(["static", "dynamic"] as const).map((k) => ({ value: k, label: GROUP_KIND[k] }))}
          value={kind}
          onChange={setKind}
        />
        <Select
          aria-label="Scope"
          placeholder="Any scope"
          w="11rem"
          clearable
          data={(["all", "company", "site"] as const).map((k) => ({
            value: k,
            label: GROUP_SCOPE[k],
          }))}
          value={scope}
          onChange={setScope}
        />
      </Group>
      {groups.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading groups" />
        </Center>
      )}
      <SaveError error={groups.error} />
      {groups.data !== undefined && rows.length === 0 && (
        <Text size="sm" c="dimmed">
          {all.length === 0
            ? "No groups yet. A group is a saved set of devices."
            : "No groups match."}
        </Text>
      )}
      {rows.length > 0 && (
        <DataTable
          id="device-groups"
          label="Groups"
          columns={canManage ? [select, ...COLUMNS] : COLUMNS}
          rows={rows}
          rowKey={(g) => g.id}
          defaultSort={{ key: "name", direction: "asc" }}
        />
      )}
      <GroupModal
        of={adding}
        onClose={() => {
          setAdding(null);
        }}
        onSaved={(g) => {
          void navigate({ to: "/groups/$shortId", params: { shortId: String(g.short_id) } });
        }}
      />
      <DeleteGroups
        groups={deleting}
        onClose={() => {
          setDeleting([]);
        }}
        onDeleted={() => {
          setDeleting([]);
          setSelected(new Set());
        }}
      />
    </Stack>
  );
}
