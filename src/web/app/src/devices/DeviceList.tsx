// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Alert,
  Button,
  Center,
  Group,
  Loader,
  Menu,
  Pagination,
  Stack,
  Tabs,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import {
  IconAlertCircle,
  IconChevronDown,
  IconDownload,
  IconFilter,
  IconListCheck,
  IconSearch,
  IconShieldCheck,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import type { SortState } from "../components/DataTable";
import { RunModal } from "../jobs/RunModal";
import { AssignPolicyModal } from "../policies/AssignPolicyModal";
import { DevicesTable } from "./DevicesTable";
import { DownloadAgentModal } from "./DownloadAgentModal";
import { devicePageQueryOptions, type DeviceSort } from "./queries";
import { useDeviceEvents } from "./useDeviceEvents";

const PAGE_SIZE = 50;

/**
 * The devices the user may see, or those of one company: counts, actions,
 * search and the table, kept up to date by the server.
 */
export function DeviceList({ companyId }: { companyId?: string }) {
  useDeviceEvents();
  const canManage = useCan("devices.manage");
  const canAssign = useCan("policies.manage");
  const canRun = useCan("scripts.run");
  const [search, setSearch] = useState("");
  const [q] = useDebouncedValue(search.trim(), 250);
  const [sort, setSort] = useState<SortState>({ key: "name", direction: "asc" });
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [downloading, setDownloading] = useState(false);
  const [assigning, setAssigning] = useState(false);
  const [running, setRunning] = useState(false);

  const list = useQuery(
    devicePageQueryOptions({
      ...(companyId === undefined ? {} : { company_id: companyId }),
      q,
      sort: sort.key as DeviceSort,
      order: sort.direction,
      offset: (page - 1) * PAGE_SIZE,
      limit: PAGE_SIZE,
    }),
  );
  const items = list.data?.items ?? [];
  const pages = Math.max(1, Math.ceil((list.data?.matching ?? 0) / PAGE_SIZE));
  // Devices can leave the page by themselves, so count those still on it.
  const chosen = items.filter((d) => selected.has(d.id));

  /** A new search, sort or page starts with nothing selected. */
  const reset = () => {
    setSelected(new Set());
  };

  return (
    <Stack gap="md">
      <Group gap="lg">
        <Title
          order={companyId === undefined ? 1 : 2}
          size={companyId === undefined ? undefined : "h3"}
        >
          Devices
        </Title>
        <Counts
          total={list.data?.total ?? 0}
          filtered={q === "" ? 0 : (list.data?.matching ?? 0)}
          selected={chosen.length}
        />
      </Group>

      <Group gap="sm">
        {canRun && (
          <Menu position="bottom-start">
            <Menu.Target>
              <Button variant="default" rightSection={<IconChevronDown aria-hidden size="1rem" />}>
                Run
              </Button>
            </Menu.Target>
            <Menu.Dropdown miw="10rem">
              <Menu.Item
                leftSection={<IconListCheck aria-hidden size="1rem" stroke={1.75} />}
                disabled={chosen.length === 0}
                onClick={() => {
                  setRunning(true);
                }}
              >
                Task
              </Menu.Item>
            </Menu.Dropdown>
          </Menu>
        )}
        {(canManage || canAssign) && (
          <Menu position="bottom-start">
            <Menu.Target>
              <Button variant="default" rightSection={<IconChevronDown aria-hidden size="1rem" />}>
                Manage
              </Button>
            </Menu.Target>
            <Menu.Dropdown>
              {canManage && (
                <Menu.Item
                  leftSection={<IconDownload aria-hidden size="1rem" stroke={1.75} />}
                  onClick={() => {
                    setDownloading(true);
                  }}
                >
                  Download Agent
                </Menu.Item>
              )}
              {canAssign && (
                <Menu.Item
                  leftSection={<IconShieldCheck aria-hidden size="1rem" stroke={1.75} />}
                  disabled={chosen.length === 0}
                  onClick={() => {
                    setAssigning(true);
                  }}
                >
                  Assign Policy
                </Menu.Item>
              )}
            </Menu.Dropdown>
          </Menu>
        )}
      </Group>

      <Group gap="sm" wrap="nowrap">
        <TextInput
          aria-label="Search devices"
          placeholder="Search by name or friendly name"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
            setPage(1);
            reset();
          }}
          maw="30rem"
          style={{ flex: 1 }}
        />
        <ActionIcon variant="default" size="input-sm" aria-label="Filters">
          <IconFilter aria-hidden size="1rem" stroke={1.75} />
        </ActionIcon>
        <Tabs value="general" ml="auto">
          <Tabs.List aria-label="Columns">
            <Tabs.Tab value="general">General</Tabs.Tab>
          </Tabs.List>
        </Tabs>
      </Group>

      {list.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading devices" />
        </Center>
      )}
      {list.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The devices could not be loaded. {list.error.message}
        </Alert>
      )}
      {list.data !== undefined && list.data.total === 0 && (
        <Text size="sm" c="dimmed">
          No devices yet.
          {canManage ? " Choose Manage, then Download Agent to add the first one." : ""}
        </Text>
      )}
      {list.data !== undefined && list.data.total > 0 && list.data.matching === 0 && (
        <Text size="sm" c="dimmed">
          No devices match &ldquo;{q}&rdquo;.
        </Text>
      )}
      {items.length > 0 && (
        <DevicesTable
          devices={items}
          showCompany={companyId === undefined}
          sort={sort}
          onSortChange={(next) => {
            setSort(next);
            setPage(1);
            reset();
          }}
          selected={selected}
          onSelectedChange={setSelected}
        />
      )}
      {(pages > 1 || page > 1) && (
        <Group justify="center">
          <Pagination
            total={pages}
            value={page}
            onChange={(p) => {
              setPage(p);
              reset();
            }}
          />
        </Group>
      )}

      <RunModal
        opened={running}
        devices={chosen}
        onClose={() => {
          setRunning(false);
        }}
      />
      <AssignPolicyModal
        devices={assigning ? chosen : []}
        onClose={() => {
          setAssigning(false);
        }}
      />
      <DownloadAgentModal
        opened={downloading}
        companyId={companyId}
        onClose={() => {
          setDownloading(false);
        }}
      />
    </Stack>
  );
}
