// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Anchor,
  Badge,
  Button,
  Group,
  Loader,
  MultiSelect,
  Pagination,
  Paper,
  RingProgress,
  SimpleGrid,
  Stack,
  Tabs,
  Text,
  TextInput,
  Title,
  UnstyledButton,
} from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import {
  IconAlertCircle,
  IconDownload,
  IconInfoCircle,
  IconRefresh,
  IconRotateClockwise,
  IconSearch,
} from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { useCan } from "../auth/guards";
import { DataTable, type Column, type SortState } from "../components/DataTable";
import { Pending } from "../components/States";
import { Facts } from "../devices/Facts";
import { useWatch } from "../devices/metrics";
import type { DeviceView } from "../devices/queries";
import { dateTime, osText } from "../devices/words";
import { StatusBadge } from "../jobs/StatusBadge";
import { isOver } from "../jobs/queries";
import { PackageLink } from "../packages/PackagePicker";
import { PolicyLink } from "../policies/PolicyLink";
import { SaveError } from "../policies/PolicyFields";
import {
  classificationColumn,
  installedByColumn,
  kbColumn,
  selectColumn,
  severityColumn,
  statusColumn,
  titleColumn,
} from "./columns";
import { HistoryTable } from "./HistoryTable";
import { InstallModal } from "./InstallModal";
import { PatchJobModal } from "./PatchJobModal";
import {
  deviceUpdatesQueryOptions,
  updatePageQueryOptions,
  useCancelOrder,
  type DeviceUpdate,
  type PatchAction,
  type PatchOrder,
  type UpdateSort,
  type UpdateStatus,
  type UpdateSummary,
} from "./queries";
import { codeText, orderText, progressText, STATUS, STATUS_COLOR, STATUSES } from "./words";

/** How a device stands with its updates, and what may be done about it. */
export function DevicePatching({ device, started }: { device: DeviceView; started: number }) {
  // What it does arrives only while somebody watches.
  useWatch(device.id, started, device.archived_at === null, false);
  const summary = useQuery(deviceUpdatesQueryOptions(device.id));
  const [statuses, setStatuses] = useState<UpdateStatus[]>([]);
  if (summary.data === undefined) return <Pending what="How it stands" error={summary.error} />;
  const s = summary.data;
  if (s.available === false || device.os_family !== "windows") {
    return (
      <Alert variant="light" color="gray" icon={<IconInfoCircle aria-hidden />}>
        Outpost patches Windows devices only. This one manages its own updates.
      </Alert>
    );
  }
  return (
    <Stack gap="md">
      <Actions device={device} />
      <Notices device={device} summary={s} />
      <Orders device={device} orders={s.orders} />
      <SimpleGrid cols={{ base: 1, lg: 3 }}>
        <Facts
          title="Summary"
          rows={[
            ["OS", osText(device)],
            ["Last Assessed", dateTime(s.assessed_at) ?? "Not yet"],
            ["Last Restart", dateTime(device.last_restart)],
            ["Next Restart At", dateTime(s.next_restart_at) ?? "None scheduled"],
          ]}
        />
        <Compliance
          summary={s}
          onChoose={(status) => {
            setStatuses([status]);
          }}
        />
        <Facts
          title="OS Patching Schedule Summary"
          rows={[
            ["Next Assessment At", scheduled(s.next_assessment_at)],
            ["Next Download At", scheduled(s.next_download_at)],
            ["Next Install At", scheduled(s.next_install_at)],
            ["Next Feature Update Install At", scheduled(s.next_feature_install_at)],
          ]}
        />
      </SimpleGrid>
      <Tabs defaultValue="updates" keepMounted={false}>
        <Tabs.List>
          <Tabs.Tab value="updates">Policy Updates</Tabs.Tab>
          <Tabs.Tab value="history">Update History</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="updates" pt="md">
          <Updates device={device} statuses={statuses} onStatuses={setStatuses} />
        </Tabs.Panel>
        <Tabs.Panel value="history" pt="md">
          <History device={device.id} />
        </Tabs.Panel>
      </Tabs>
    </Stack>
  );
}

const scheduled = (at: string | null) => dateTime(at) ?? "Not scheduled";

function Actions({ device }: { device: DeviceView }) {
  const canPatch = useCan("patching.manage");
  const canRestart = useCan("devices.manage");
  const [asking, setAsking] = useState<PatchAction | null>(null);
  if (device.archived_at !== null || (!canPatch && !canRestart)) return null;
  const button = (action: PatchAction, label: string, icon: ReactNode) => (
    <Button
      variant="default"
      leftSection={icon}
      onClick={() => {
        setAsking(action);
      }}
    >
      {label}
    </Button>
  );
  return (
    <Group gap="sm">
      {canPatch && (
        <>
          {button("assess", "Run Assessment", <IconRefresh aria-hidden size="1rem" />)}
          {button("install_all", "Install Updates Now", <IconDownload aria-hidden size="1rem" />)}
        </>
      )}
      {canRestart &&
        button("restart", "Restart", <IconRotateClockwise aria-hidden size="1rem" />)}
      <PatchJobModal
        action={asking}
        devices={[{ id: device.id, name: device.name }]}
        onClose={() => {
          setAsking(null);
        }}
      />
    </Group>
  );
}

function Notice({
  color,
  children,
}: {
  color: "gray" | "yellow" | "red" | "blue";
  children: ReactNode;
}) {
  const Icon = color === "red" || color === "yellow" ? IconAlertCircle : IconInfoCircle;
  return (
    <Alert color={color} variant="light" icon={<Icon aria-hidden />}>
      <Text size="sm">{children}</Text>
    </Alert>
  );
}

/** What stands in the way, what it does, and what to change. */
function Notices({ device, summary: s }: { device: DeviceView; summary: UpdateSummary }) {
  const where = (
    <>
      the package <PackageLink of={device.policy.package} />{" "}
      {device.policy.package_is_default
        ? `(the default, for the site ${device.site.name})`
        : `of the site ${device.site.name}`}
    </>
  );
  return (
    <>
      {s.restart_pending_since !== null && (
        <Notice color="yellow">
          A restart is pending since {dateTime(s.restart_pending_since)}.
        </Notice>
      )}
      {s.progress !== null && (
        <Alert color="blue" variant="light" icon={<Loader size="xs" aria-hidden />}>
          <Text size="sm" aria-live="polite">
            {progressText(s.progress)}
          </Text>
        </Alert>
      )}
      {s.policy === null ? (
        <Notice color="gray">
          No update policy applies, so Outpost patches nothing here. To change that, give {where} a{" "}
          {device.device_type === "desktop" ? "Desktop" : "Server"} Updates policy.
        </Notice>
      ) : (
        !s.automation_wanted && (
          <Notice color="gray">
            Update automation is off in the policy <PolicyLink policy={s.policy} />, from {where}.
            Windows manages its own updates
            {s.restored_at === null ? "" : ` since ${dateTime(s.restored_at) ?? ""}`}.
          </Notice>
        )
      )}
      {s.policy !== null && s.available !== null && !s.applied && (
        <Notice color="gray">The device has not applied the policy as it is now yet.</Notice>
      )}
      {s.settings_problem !== "" && (
        <Notice color="red">
          Windows&rsquo; settings could not be changed. {s.settings_problem}
        </Notice>
      )}
      {s.held.length > 0 && (
        <Notice color="yellow">
          Something else, such as a domain, holds these settings, and they stay as they are:{" "}
          {s.held.join(", ")}.
        </Notice>
      )}
      {s.assessment_failed_at !== null && (
        <Notice color="red">
          The assessment of {dateTime(s.assessment_failed_at)} failed
          {s.error_code === null ? "" : ` with ${codeText(s.error_code) ?? ""}`}. {s.error} What is
          shown is from the last one that worked.
        </Notice>
      )}
    </>
  );
}

/** What people asked of it: all that is not over, or else the last. */
function Orders({ device, orders }: { device: DeviceView; orders: readonly PatchOrder[] }) {
  const canPatch = useCan("patching.manage");
  const canRestart = useCan("devices.manage");
  const cancel = useCancelOrder();
  const open = orders.filter((o) => !isOver(o.status));
  const shown = open.length > 0 ? open : orders.slice(0, 1);
  if (shown.length === 0) return null;
  return (
    <Paper withBorder p="sm" component="section" aria-label="Asked For">
      <Stack gap="xs">
        <SaveError error={cancel.error} />
        {shown.map((o) => (
          <Group key={o.id} gap="sm">
            <StatusBadge status={o.status} />
            <Text size="sm" fw={500}>
              {orderText(o)}
            </Text>
            <Text size="sm" c="dimmed">
              {dateTime(o.created_at)}
              {o.started_by === null ? "" : ` by ${o.started_by}`}
            </Text>
            {o.reason !== "" && <Text size="sm">{o.reason}</Text>}
            {!isOver(o.status) &&
              device.archived_at === null &&
              (o.kind === "restart" ? canRestart : canPatch) && (
                <Button
                  size="compact-xs"
                  variant="subtle"
                  color="gray"
                  disabled={o.cancel_requested || cancel.isPending}
                  onClick={() => {
                    cancel.mutate(o.id);
                  }}
                >
                  {o.cancel_requested ? "Cancelling" : "Cancel"}
                </Button>
              )}
          </Group>
        ))}
      </Stack>
    </Paper>
  );
}

/** Those that count, in the order they are drawn. */
const COUNTED = ["installed", "pending", "missing"] as const;

function Compliance({
  summary: s,
  onChoose,
}: {
  summary: UpdateSummary;
  onChoose: (status: UpdateStatus) => void;
}) {
  const total = COUNTED.reduce((sum, status) => sum + s.updates[status], 0);
  return (
    <Paper withBorder p="md" component="section" aria-label="OS Patch Policy Compliance">
      <Title order={2} size="h4" mb="xs">
        OS Patch Policy Compliance
      </Title>
      <Group gap="lg" wrap="nowrap">
        <RingProgress
          size={136}
          thickness={14}
          sections={COUNTED.filter((status) => s.updates[status] > 0).map((status) => ({
            value: (s.updates[status] / total) * 100,
            color: STATUS_COLOR[status],
            tooltip: `${STATUS[status]}: ${String(s.updates[status])}`,
            style: { cursor: "pointer" },
            onClick: () => {
              onChoose(status);
            },
          }))}
          label={
            <Text ta="center" fw={600} size="lg">
              {s.compliance === null ? "—" : `${String(s.compliance)}%`}
            </Text>
          }
        />
        <Stack gap="xs">
          {COUNTED.map((status) => (
            <UnstyledButton
              key={status}
              onClick={() => {
                onChoose(status);
              }}
            >
              <Group gap="xs" wrap="nowrap">
                <Badge size="xs" circle color={STATUS_COLOR[status]} aria-hidden />
                <Text size="sm">
                  {STATUS[status]}{" "}
                  <Text span inherit fw={600}>
                    {s.updates[status]}
                  </Text>
                </Text>
              </Group>
            </UnstyledButton>
          ))}
        </Stack>
      </Group>
      {total === 0 && (
        <Text size="sm" c="dimmed" mt="xs">
          {s.policy === null || !s.automation_wanted
            ? "Update automation is off."
            : s.assessed_at === null
              ? "Not assessed yet."
              : "The policy covers no updates of this device."}
        </Text>
      )}
    </Paper>
  );
}

const PAGE_SIZE = 50;

function Updates({
  device,
  statuses,
  onStatuses,
}: {
  device: DeviceView;
  statuses: UpdateStatus[];
  onStatuses: (statuses: UpdateStatus[]) => void;
}) {
  const canInstall = useCan("patching.manage") && device.archived_at === null;
  const [search, setSearch] = useState("");
  const [q] = useDebouncedValue(search.trim(), 250);
  const [sort, setSort] = useState<SortState>({ key: "status", direction: "asc" });
  const [at, setAt] = useState({ page: 1, of: "" });
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [installing, setInstalling] = useState<readonly DeviceUpdate[]>([]);
  // Another filter begins at the first page, also when the ring set it.
  const filter = `${q} ${statuses.join(",")}`;
  const page = at.of === filter ? at.page : 1;
  const list = useQuery(
    updatePageQueryOptions({
      device_id: device.id,
      q: q === "" ? undefined : q,
      status: statuses.length === 0 ? undefined : statuses.join(","),
      sort: sort.key as UpdateSort,
      order: sort.direction,
      offset: (page - 1) * PAGE_SIZE,
      limit: PAGE_SIZE,
    }),
  );
  const rows = list.data?.items ?? [];
  const chosen = rows.filter((u) => u.installable && selected.has(u.id));
  const pages = Math.max(1, Math.ceil((list.data?.matching ?? 0) / PAGE_SIZE));
  const columns: Column<DeviceUpdate>[] = [
    ...(canInstall
      ? [
          selectColumn<DeviceUpdate>({
            rows,
            rowKey: (u) => u.id,
            name: (u) => u.title,
            can: (u) => u.installable,
            selected,
            onChange: setSelected,
          }),
        ]
      : []),
    kbColumn,
    titleColumn,
    statusColumn,
    classificationColumn,
    severityColumn,
    installedByColumn,
  ];
  return (
    <Stack gap="md">
      <Group gap="sm" align="flex-end">
        <TextInput
          aria-label="Search updates"
          placeholder="Search by KB or title"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          w="20rem"
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
          }}
        />
        <MultiSelect
          aria-label="Status"
          placeholder={statuses.length === 0 ? "Any status" : undefined}
          miw="13rem"
          clearable
          data={STATUSES.map((s) => ({ value: s, label: STATUS[s] }))}
          value={statuses}
          onChange={onStatuses}
        />
        {canInstall && (
          <Button
            ml="auto"
            leftSection={<IconDownload aria-hidden size="1rem" />}
            disabled={chosen.length === 0}
            onClick={() => {
              setInstalling(chosen);
            }}
          >
            Install
          </Button>
        )}
      </Group>
      {list.data === undefined ? (
        <Pending what="The updates" error={list.error} />
      ) : rows.length === 0 ? (
        <Text size="sm" c="dimmed">
          {q === "" && statuses.length === 0 ? "No updates are known yet." : "No updates match. "}
          {statuses.length > 0 && (
            <Anchor
              component="button"
              type="button"
              size="sm"
              onClick={() => {
                onStatuses([]);
              }}
            >
              Show every status
            </Anchor>
          )}
        </Text>
      ) : (
        <DataTable
          id="device-updates"
          label="Policy Updates"
          columns={columns}
          rows={rows}
          rowKey={(u) => u.id}
          sort={sort}
          onSortChange={setSort}
          minWidth="76rem"
        />
      )}
      {(pages > 1 || page > 1) && (
        <Group justify="center">
          <Pagination
            total={pages}
            value={page}
            onChange={(p) => {
              setAt({ page: p, of: filter });
              setSelected(new Set());
            }}
          />
        </Group>
      )}
      <InstallModal
        updates={installing}
        onClose={() => {
          setInstalling([]);
        }}
        onDone={() => {
          setInstalling([]);
          setSelected(new Set());
        }}
      />
    </Stack>
  );
}

function History({ device }: { device: string }) {
  const [page, setPage] = useState(1);
  return (
    <HistoryTable
      filter={{ device_id: device }}
      page={page}
      onPage={setPage}
      none="Outpost has installed nothing on it yet."
    />
  );
}
