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
  TextInput,
  Title,
} from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import {
  IconAlertCircle,
  IconCheck,
  IconChevronDown,
  IconSearch,
  IconX,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useCan } from "../auth/guards";
import { Counts } from "../components/Counts";
import type { SortState } from "../components/DataTable";
import { AlertsTable } from "./AlertsTable";
import {
  alertPageQueryOptions,
  useAlertDeed,
  type AlertDeed,
  type AlertSort,
  type AlertStatus,
} from "./queries";

const PAGE_SIZE = 50;
const NEWEST: SortState = { key: "opened", direction: "desc" };

/**
 * The alerts the user may see, or those of one company or device: counts,
 * actions, search and the table. The page around it follows the event stream.
 */
export function AlertList({ companyId, deviceId }: { companyId?: string; deviceId?: string }) {
  const canManage = useCan("alerts.manage");
  const deed = useAlertDeed();
  const [status, setStatus] = useState<AlertStatus>("open");
  const [search, setSearch] = useState("");
  const [q] = useDebouncedValue(search.trim(), 250);
  const [sort, setSort] = useState<SortState>(NEWEST);
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(new Set());

  const list = useQuery(
    alertPageQueryOptions({
      status,
      ...(companyId === undefined ? {} : { company_id: companyId }),
      ...(deviceId === undefined ? {} : { device_id: deviceId }),
      q,
      sort: sort.key as AlertSort,
      order: sort.direction,
      offset: (page - 1) * PAGE_SIZE,
      limit: PAGE_SIZE,
    }),
  );
  const items = list.data?.items ?? [];
  const pages = Math.max(1, Math.ceil((list.data?.matching ?? 0) / PAGE_SIZE));
  // Alerts leave the page by themselves, so count those still on it.
  const chosen = items.filter((a) => selected.has(a.id));
  const unseen = chosen.filter((a) => a.acknowledged_at === null);

  /** A new tab, search, sort or page starts with nothing selected. */
  const restart = () => {
    setPage(1);
    setSelected(new Set());
  };
  const act = (what: AlertDeed, alerts: typeof chosen) => {
    deed.mutate(
      { deed: what, ids: alerts.map((a) => a.id) },
      {
        onSuccess: () => {
          setSelected(new Set());
        },
      },
    );
  };
  const whole = companyId === undefined && deviceId === undefined;

  return (
    <Stack gap="md">
      <Group gap="lg">
        <Title order={whole ? 1 : 2} size={whole ? undefined : "h3"}>
          Alerts
        </Title>
        <Counts
          total={list.data?.total ?? 0}
          filtered={q === "" ? 0 : (list.data?.matching ?? 0)}
          selected={chosen.length}
        />
      </Group>

      {canManage && (
        <Group gap="sm">
          <Menu position="bottom-start">
            <Menu.Target>
              <Button
                variant="default"
                loading={deed.isPending}
                rightSection={<IconChevronDown aria-hidden size="1rem" />}
              >
                Manage
              </Button>
            </Menu.Target>
            <Menu.Dropdown>
              <Menu.Item
                leftSection={<IconCheck aria-hidden size="1rem" stroke={1.75} />}
                disabled={status === "closed" || unseen.length === 0}
                onClick={() => {
                  act("acknowledge", unseen);
                }}
              >
                Acknowledge
              </Menu.Item>
              <Menu.Item
                leftSection={<IconX aria-hidden size="1rem" stroke={1.75} />}
                disabled={status === "closed" || chosen.length === 0}
                onClick={() => {
                  act("close", chosen);
                }}
              >
                Close
              </Menu.Item>
            </Menu.Dropdown>
          </Menu>
        </Group>
      )}

      <Group gap="sm" wrap="nowrap">
        <TextInput
          aria-label="Search alerts"
          placeholder={
            deviceId === undefined
              ? "Search by alert, message or device"
              : "Search by alert or message"
          }
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
            restart();
          }}
          maw="30rem"
          style={{ flex: 1 }}
        />
        <Tabs
          value={status}
          onChange={(v) => {
            setStatus(v === "closed" ? "closed" : "open");
            setSort(NEWEST);
            restart();
          }}
          ml="auto"
        >
          <Tabs.List aria-label="Which alerts">
            <Tabs.Tab value="open">Open</Tabs.Tab>
            <Tabs.Tab value="closed">Closed</Tabs.Tab>
          </Tabs.List>
        </Tabs>
      </Group>

      {deed.isError && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {deed.error.message}
        </Alert>
      )}
      {list.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading alerts" />
        </Center>
      )}
      {list.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          The alerts could not be loaded. {list.error.message}
        </Alert>
      )}
      {list.data?.total === 0 && (
        <Text size="sm" c="dimmed">
          {status === "open" ? "No open alerts." : "No closed alerts."}
        </Text>
      )}
      {list.data !== undefined && list.data.total > 0 && list.data.matching === 0 && (
        <Text size="sm" c="dimmed">
          No alerts match &ldquo;{q}&rdquo;.
        </Text>
      )}
      {items.length > 0 && (
        <AlertsTable
          alerts={items}
          status={status}
          showCompany={whole}
          showDevice={deviceId === undefined}
          sort={sort}
          onSortChange={(next) => {
            setSort(next);
            restart();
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
              setSelected(new Set());
            }}
          />
        </Group>
      )}
    </Stack>
  );
}
