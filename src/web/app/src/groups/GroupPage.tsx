// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Badge, Button, Group, Stack, Tabs, Text, Title } from "@mantine/core";
import { IconPencil, IconTrash } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { DataTable } from "../components/DataTable";
import { Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { DeviceList } from "../devices/DeviceList";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { SaveBar, SaveError } from "../policies/PolicyFields";
import { useCurrentGroup } from "./currentGroup";
import { DeleteGroups } from "./DeleteGroups";
import { GroupLink } from "./GroupLink";
import { GroupModal } from "./GroupModal";
import {
  groupUsersQueryOptions,
  useCanManageGroups,
  useSaveGroup,
  type DeviceGroupDetail,
  type GroupRules,
} from "./queries";
import { draftRules, rulesOf } from "./rules";
import { RulesEditor } from "./RulesEditor";
import { GROUP_KIND, scopeText } from "./words";

const route = getRouteApi("/_app/groups/$shortId");

/** One group: its devices, its rules, and what uses it. */
export function GroupPage() {
  useDeviceEvents();
  const { data: group, error } = useCurrentGroup();
  usePageTitle(group?.name ?? "Group");
  return group === undefined ? (
    <Pending what="The group" error={error} />
  ) : (
    <Page key={group.id} group={group} />
  );
}

function Page({ group }: { group: DeviceGroupDetail }) {
  const navigate = useNavigate();
  const search = route.useSearch();
  const goHere = route.useNavigate();
  const canManage = useCanManageGroups(group.scope);
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  return (
    <Stack gap="md">
      <Group justify="space-between" align="flex-start">
        <Stack gap={4} miw={0}>
          <Group gap="sm" wrap="nowrap" miw={0}>
            <Title order={1} style={{ overflowWrap: "anywhere" }}>
              {group.name}
            </Title>
            <Badge variant="light" style={{ flex: "none" }}>
              {GROUP_KIND[group.kind]}
            </Badge>
          </Group>
          <Text size="sm" c="dimmed">
            Scope: {scopeText(group)}
          </Text>
          {group.description !== "" && <Text size="sm">{group.description}</Text>}
        </Stack>
        {canManage && (
          <Group gap="sm">
            <Button
              variant="default"
              leftSection={<IconPencil aria-hidden size="1rem" />}
              onClick={() => {
                setEditing(true);
              }}
            >
              Edit
            </Button>
            <Button
              variant="default"
              leftSection={<IconTrash aria-hidden size="1rem" />}
              onClick={() => {
                setDeleting(true);
              }}
            >
              Delete
            </Button>
          </Group>
        )}
      </Group>
      <Tabs defaultValue="devices" keepMounted={false}>
        <Tabs.List>
          <Tabs.Tab value="devices">Devices</Tabs.Tab>
          {group.rules !== null && <Tabs.Tab value="rules">Rules</Tabs.Tab>}
          <Tabs.Tab value="used-by">Used By</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="devices" pt="md">
          <DeviceList
            of={group}
            search={search}
            onSearch={(next) => {
              void goHere({ search: next, replace: true });
            }}
          />
        </Tabs.Panel>
        {group.rules !== null && (
          <Tabs.Panel value="rules" pt="md">
            <Rules group={group} rules={group.rules} canManage={canManage} />
          </Tabs.Panel>
        )}
        <Tabs.Panel value="used-by" pt="md">
          <UsedBy id={group.id} />
        </Tabs.Panel>
      </Tabs>
      <GroupModal
        of={editing ? group : null}
        onClose={() => {
          setEditing(false);
        }}
        onSaved={() => {
          setEditing(false);
        }}
      />
      <DeleteGroups
        groups={deleting ? [group] : []}
        onClose={() => {
          setDeleting(false);
        }}
        onDeleted={() => {
          void navigate({ to: "/groups" });
        }}
      />
    </Stack>
  );
}

function Rules({
  group,
  rules,
  canManage,
}: {
  group: DeviceGroupDetail;
  rules: GroupRules;
  canManage: boolean;
}) {
  const save = useSaveGroup();
  const [draft, setDraft] = useState(() => draftRules(rules));
  const [dirty, setDirty] = useState(false);
  const now = rulesOf(draft);
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        if (now === null) return;
        const { id, name, description, scope } = group;
        save.mutate(
          { id, body: { name, description, scope, rules: now } },
          {
            onSuccess: () => {
              setDirty(false);
            },
          },
        );
      }}
    >
      <Stack gap="md">
        <SaveError error={save.error} />
        <RulesEditor
          value={draft}
          onChange={(next) => {
            setDraft(next);
            setDirty(true);
            save.reset();
          }}
          scope={group.scope}
          own={group.id}
          names={group.names}
          disabled={!canManage}
        />
        {canManage && (
          <SaveBar
            dirty={dirty && now !== null}
            saving={save.isPending}
            saved={save.isSuccess && !dirty}
            onCancel={() => {
              setDraft(draftRules(rules));
              setDirty(false);
              save.reset();
            }}
          />
        )}
      </Stack>
    </form>
  );
}

const USER_KIND = {
  group: "Rule of a group",
  exclusion: "Exclusion",
  scheduled_task: "Scheduled task",
} as const;

function UsedBy({ id }: { id: string }) {
  const users = useQuery(groupUsersQueryOptions(id));
  if (users.data === undefined) return <Pending what="What uses the group" error={users.error} />;
  if (users.data.length === 0) {
    return (
      <Text size="sm" c="dimmed">
        Nothing uses this group.
      </Text>
    );
  }
  return (
    <DataTable
      id="device-group-users"
      label="Used By"
      rows={users.data}
      rowKey={(u) => u.id}
      columns={[
        {
          key: "name",
          header: "Name",
          sortValue: (u) => u.name,
          render: (u) =>
            u.kind === "group" ? (
              <GroupLink of={u} />
            ) : u.kind === "exclusion" ? (
              <Anchor size="sm" renderRoot={(props) => <Link to="/exclusions" {...props} />}>
                {u.name}
              </Anchor>
            ) : (
              <Anchor
                size="sm"
                renderRoot={(props) => (
                  <Link
                    to="/scheduled-tasks/$shortId"
                    params={{ shortId: String(u.short_id) }}
                    {...props}
                  />
                )}
              >
                {u.name}
              </Anchor>
            ),
        },
        {
          key: "kind",
          header: "Type",
          sortValue: (u) => u.kind,
          render: (u) => USER_KIND[u.kind],
        },
      ]}
    />
  );
}
