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
  IconTrash,
  IconTrashOff,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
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
import { needsExtras } from "./columns";
import { DevicesTable } from "./DevicesTable";
import { DeviceSearchBox } from "./DeviceSearchBox";
import type { DeviceSearch } from "./deviceSearch";
import { DownloadAgentModal } from "./DownloadAgentModal";
import { devicePageQueryOptions, useUninstall, type DeviceSort } from "./queries";
import { BUILT_IN, isBuiltIn, viewsQueryOptions, type DeviceTable } from "./views";
import { ViewsMenu } from "./ViewsMenu";
import { ViewTabs } from "./ViewTabs";
import { filterParams } from "./search";
import { UninstallModal } from "./Uninstall";
import { useDeviceEvents } from "./useDeviceEvents";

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
  // Null: as the view has it.
  const [sorted, setSorted] = useState<SortState | null>(null);
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [downloading, setDownloading] = useState(false);
  const [patching, setPatching] = useState<PatchAction | null>(null);
  const [running, setRunning] = useState(false);
  const [adding, setAdding] = useState(false);
  const [uninstalling, setUninstalling] = useState(false);
  const keep = useUninstall("cancel");

  const filters = filterParams(search);
  const views = useQuery(viewsQueryOptions);
  const own = views.data ?? [];
  // The address names the view. Without one, the view that opens first does.
  const first = own.find((v) => v.opens_first)?.id;
  const named = search.view ?? first ?? "general";
  const mine = own.find((v) => v.id === named);
  // Somebody else's, or one that is gone.
  const view = mine !== undefined || isBuiltIn(named) ? named : "general";
  const table: DeviceTable = mine ?? BUILT_IN[isBuiltIn(view) ? view : "general"];
  useEffect(() => {
    if (search.view === undefined && first !== undefined) onSearch({ ...search, view: first });
  });
  // Which view it is may still be to come.
  const settled = isBuiltIn(search.view ?? "") || !views.isPending;
  const sort: SortState = sorted ?? {
    key: table.sort,
    direction: table.descending ? "desc" : "asc",
  };
  const pageSize = table.rows_per_page;
  const columns = table.columns.filter((c) => c !== "company" || companyId === undefined);
  const conditions = mine !== undefined && mine.conditions.length > 0 ? { view: mine.id } : {};

  const list = useQuery({
    ...devicePageQueryOptions({
      ...(companyId === undefined ? {} : { company_id: companyId }),
      ...(group === undefined ? {} : { group_id: group }),
      ...filters,
      sort: sort.key as DeviceSort,
      order: sort.direction,
      ...conditions,
      ...(needsExtras(columns) ? { extras: true } : {}),
      offset: (page - 1) * pageSize,
      limit: pageSize,
    }),
    enabled: settled,
    refetchInterval: table.refresh_seconds === 0 ? false : table.refresh_seconds * 1000,
  });
  const items = list.data?.items ?? [];
  const pages = Math.max(1, Math.ceil((list.data?.matching ?? 0) / pageSize));
  // Devices can leave the page by themselves, so count those still on it.
  const chosen = items.filter((d) => selected.has(d.id));
  const leaving = chosen.filter((d) => d.uninstall !== null);

  /** A new search, sort or page starts with nothing selected. */
  const reset = () => {
    setSelected(new Set());
  };
  const narrowed = Object.keys({ ...filters, ...conditions }).length > 0;
  const change = (next: DeviceSearch) => {
    onSearch({ ...search, ...next });
    setPage(1);
    reset();
  };
  const choose = (next: string) => {
    setSorted(null);
    change({ view: next });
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
              {canManage && (
                <>
                  <Menu.Item
                    leftSection={<IconTrash aria-hidden size="1rem" stroke={1.75} />}
                    disabled={chosen.length === 0}
                    onClick={() => {
                      setUninstalling(true);
                    }}
                  >
                    Uninstall Agent
                  </Menu.Item>
                  <Menu.Item
                    leftSection={<IconTrashOff aria-hidden size="1rem" stroke={1.75} />}
                    disabled={leaving.length === 0}
                    onClick={() => {
                      keep.mutate(leaving.map((d) => d.id));
                    }}
                  >
                    Cancel Uninstall
                  </Menu.Item>
                </>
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
            ...conditions,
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
        <ViewTabs
          tabs={[
            ...Object.entries(BUILT_IN).map(([value, t]) => ({ value, label: t.name })),
            ...own.filter((v) => v.starred).map((v) => ({ value: v.id, label: v.name })),
          ]}
          value={mine === undefined || mine.starred ? view : null}
          onChange={choose}
        />
        <ViewsMenu views={own} chosen={view} onChoose={choose} />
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
          // On a company's page they have other columns, so other widths.
          id={`${companyId === undefined ? "devices" : "company-devices"}${view === "general" ? "" : `-${view}`}`}
          columns={columns}
          density={table.density}
          devices={items}
          extras={list.data?.extras ?? []}
          sort={sort}
          onSortChange={(next) => {
            setSorted(next);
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
      {keep.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {keep.error.message}
        </Alert>
      )}
      <UninstallModal
        devices={chosen}
        opened={uninstalling}
        onClose={() => {
          setUninstalling(false);
        }}
      />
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
