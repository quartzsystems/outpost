// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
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
  Title,
} from "@mantine/core";
import {
  IconAlertCircle,
  IconChevronDown,
  IconDownload,
  IconListCheck,
  IconPlus,
  IconRefresh,
  IconRefreshDot,
  IconRotateClockwise,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import type { SortState } from "../components/DataTable";
import { AddDevices } from "../groups/AddDevices";
import { useCanManageGroups, useChangeMembers, type DeviceGroup } from "../groups/queries";
import { FilterChips } from "./FilterChips";
import { GroupFilter } from "./GroupFilter";
import { RunModal } from "../jobs/RunModal";
import { PatchJobModal } from "../patching/PatchJobModal";
import type { PatchAction } from "../patching/queries";
import { ACTION } from "../patching/words";
import { DevicesTable, type DeviceColumns } from "./DevicesTable";
import { DeviceSearchBox } from "./DeviceSearchBox";
import type { DeviceSearch } from "./deviceSearch";
import { DownloadAgentModal } from "./DownloadAgentModal";
import { devicePageQueryOptions, type DeviceSort } from "./queries";
import { filterParams } from "./search";
import { useDeviceEvents } from "./useDeviceEvents";

const PAGE_SIZE = 50;

/**
 * The devices the user may see, or those of one company or one group: counts,
 * actions, search and the table, kept up to date by the server.
 */
export function DeviceList({
  companyId,
  search,
  onSearch,
  of,
}: {
  companyId?: string;
  /** Which devices are shown; the address has it. */
  search: DeviceSearch;
  onSearch: (search: DeviceSearch) => void;
  /** The group whose own page this is on. */
  of?: DeviceGroup;
}) {
  useDeviceEvents();
  const canManage = useCan("devices.manage");
  const canRun = useCan("scripts.run");
  const canPatch = useCan("patching.manage");
  const canChange = useCanManageGroups(of?.scope) && of?.kind === "static";
  const leave = useChangeMembers();
  const group = of?.id ?? search.group;
  // Names of the companies and sites that were searched for.
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  const [sort, setSort] = useState<SortState>({ key: "name", direction: "asc" });
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [downloading, setDownloading] = useState(false);
  const [show, setShow] = useState<DeviceColumns>("general");
  const [patching, setPatching] = useState<PatchAction | null>(null);
  const [running, setRunning] = useState(false);
  const [adding, setAdding] = useState(false);

  const filters = filterParams(search);
  const list = useQuery(
    devicePageQueryOptions({
      ...(companyId === undefined ? {} : { company_id: companyId }),
      ...(group === undefined ? {} : { group_id: group }),
      ...filters,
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
  const narrowed = Object.keys(filters).length > 0;
  const change = (next: DeviceSearch) => {
    onSearch({ ...search, ...next });
    setPage(1);
    reset();
  };

  const patch = (action: PatchAction, Icon: typeof IconRefresh) => (
    <Menu.Item
      leftSection={<Icon aria-hidden size="1rem" stroke={1.75} />}
      disabled={chosen.length === 0}
      onClick={() => {
        setPatching(action);
      }}
    >
      {ACTION[action]}
    </Menu.Item>
  );

  return (
    <Stack gap="md">
      <Group gap="lg">
        {of === undefined && (
          <Title
            order={companyId === undefined ? 1 : 2}
            size={companyId === undefined ? undefined : "h3"}
          >
            {companyId === undefined ? "Devices" : "Agents"}
          </Title>
        )}
        <Counts
          total={list.data?.total ?? 0}
          filtered={narrowed ? (list.data?.matching ?? 0) : 0}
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
        {canChange && (
          <>
            <Button
              leftSection={<IconPlus aria-hidden size="1rem" />}
              onClick={() => {
                setAdding(true);
              }}
            >
              Add Devices
            </Button>
            <Button
              variant="default"
              disabled={chosen.length === 0}
              loading={leave.isPending}
              onClick={() => {
                leave.mutate(
                  { group: of.id, devices: chosen.map((d) => d.id), join: false },
                  { onSuccess: reset },
                );
              }}
            >
              Remove
            </Button>
          </>
        )}
        {(canManage || canPatch) && (
          <Menu position="bottom-start">
            <Menu.Target>
              <Button variant="default" rightSection={<IconChevronDown aria-hidden size="1rem" />}>
                Manage
              </Button>
            </Menu.Target>
            <Menu.Dropdown>
              {canPatch && (
                <>
                  {patch("assess", IconRefresh)}
                  {patch("install_all", IconRefreshDot)}
                </>
              )}
              {canManage && patch("restart", IconRotateClockwise)}
              {of === undefined && canManage && (
                <Menu.Item
                  leftSection={<IconDownload aria-hidden size="1rem" stroke={1.75} />}
                  onClick={() => {
                    setDownloading(true);
                  }}
                >
                  Download Agent
                </Menu.Item>
              )}
            </Menu.Dropdown>
          </Menu>
        )}
      </Group>

      <Group gap="sm" wrap="nowrap">
        <DeviceSearchBox
          scope={{
            ...(companyId === undefined ? {} : { company_id: companyId }),
            ...(group === undefined ? {} : { group_id: group }),
          }}
          onFilter={(next, name) => {
            const id = next.company ?? next.site;
            if (id !== undefined && name !== undefined) setNames(new Map(names).set(id, name));
            change(next);
          }}
        />
        <FilterChips
          search={search}
          names={names}
          devices={items}
          onRemove={(keys) => {
            change(Object.fromEntries(keys.map((k) => [k, undefined])));
          }}
        />
        {of === undefined && (
          <GroupFilter
            companyId={companyId}
            value={search.group}
            onChange={(next) => {
              change({ group: next });
            }}
          />
        )}
        <Tabs
          value={show}
          ml="auto"
          onChange={(next) => {
            if (next !== "general" && next !== "patching") return;
            setShow(next);
            // The order may be by a column that is no longer there.
            setSort({ key: "name", direction: "asc" });
            setPage(1);
            reset();
          }}
        >
          <Tabs.List aria-label="Columns">
            <Tabs.Tab value="general">General</Tabs.Tab>
            <Tabs.Tab value="patching">Patching</Tabs.Tab>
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
          {group === undefined ? "No devices yet." : "No devices in this group."}
          {canManage && group === undefined
            ? " Choose Manage, then Download Agent to add the first one."
            : ""}
        </Text>
      )}
      {list.data !== undefined && list.data.total > 0 && list.data.matching === 0 && (
        <Text size="sm" c="dimmed">
          No devices match.
        </Text>
      )}
      {items.length > 0 && (
        <DevicesTable
          show={show}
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

      {leave.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {leave.error.message}
        </Alert>
      )}
      <AddDevices
        to={adding && of !== undefined ? of : null}
        onClose={() => {
          setAdding(false);
        }}
      />
      <PatchJobModal
        action={patching}
        devices={chosen}
        onClose={() => {
          setPatching(null);
        }}
      />
      <RunModal
        opened={running}
        devices={chosen}
        onClose={() => {
          setRunning(false);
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
