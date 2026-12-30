// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Anchor,
  Badge,
  Button,
  Center,
  Group,
  Loader,
  Paper,
  Select,
  SimpleGrid,
  Stack,
  Tabs,
  Text,
  Title,
} from "@mantine/core";
import { IconAlertCircle, IconArchive } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { AlertList } from "../alerts/AlertList";
import { alertPageQueryOptions } from "../alerts/queries";
import { AlertCount, SeverityDot } from "../alerts/Severity";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { usePageTitle } from "../components/usePageTitle";
import { DeviceTasks } from "../jobs/DeviceTasks";
import { GroupLink } from "../groups/GroupLink";
import { groupsOfDeviceQueryOptions } from "../groups/queries";
import { DevicePatching } from "../patching/DevicePatching";
import { PackageLink } from "../packages/PackagePicker";
import { PolicyLink } from "../policies/PolicyLink";
import { RemoteSessions } from "../remote/RemoteSessions";
import { StoredCredentials } from "../remote/StoredCredentials";
import { ArchiveDeviceModal } from "./ArchiveDeviceModal";
import { useCurrentDevice } from "./currentDevice";
import { DeviceCharts } from "./DeviceCharts";
import { Facts } from "./Facts";
import { FriendlyName } from "./FriendlyName";
import { InventoryTab, SoftwareTab } from "./Inventory";
import { OsIcon } from "./OsIcon";
import { useUpdateDevice, type DeviceView } from "./queries";
import { RemoteMenu } from "./RemoteMenu";
import { Connected, StatusDot } from "./StatusDot";
import { useDeviceEvents } from "./useDeviceEvents";
import { clockText, dateTime, deviceType, osText, statusText } from "./words";

/** Everything known about one device. */
export function DevicePage() {
  const started = useDeviceEvents();
  const { data: device, error } = useCurrentDevice();
  usePageTitle(device?.name ?? "Device");
  if (device !== undefined) return <Device device={device} started={started} />;
  if (error === null) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading device" />
      </Center>
    );
  }
  const missing = error instanceof ApiProblem && (error.status === 404 || error.status === 403);
  return (
    <Alert
      color={missing ? "yellow" : "red"}
      variant="light"
      icon={<IconAlertCircle aria-hidden />}
      maw="40rem"
    >
      {missing
        ? "There is no such device, or you cannot access it."
        : `The device could not be loaded. ${error.message}`}
    </Alert>
  );
}

function agentRows(agent: DeviceView["agents"]["rmm"]): [string, ReactNode][] {
  return [
    [
      "Status",
      <Group key="status" gap="xs" wrap="nowrap">
        <StatusDot agent={agent} />
        <Text size="sm">{statusText(agent)}</Text>
      </Group>,
    ],
    ["Version", agent.version],
    ["First seen", dateTime(agent.first_seen_at)],
    ["Last seen", dateTime(agent.last_seen_at)],
  ];
}

function Device({ device, started }: { device: DeviceView; started: number }) {
  const navigate = useNavigate();
  const mayManage = useCan("devices.manage");
  const canManage = mayManage && device.archived_at === null;
  const [archiving, setArchiving] = useState(false);

  return (
    <Stack gap="lg">
      <Group justify="space-between">
        <Group gap="sm" wrap="nowrap" miw={0}>
          <StatusDot agent={device.agents.rmm} alerts={device.alerts.open} />
          <Connected user={device.remote_user} />
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {device.name}
          </Title>
          {device.archived_at !== null && (
            <Badge color="gray" variant="light">
              Archived
            </Badge>
          )}
        </Group>
        <Group gap="sm">
          {device.archived_at === null && <RemoteMenu device={device} size="sm" />}
          {canManage && (
            <Button
              variant="default"
              leftSection={<IconArchive aria-hidden size="1rem" />}
              onClick={() => {
                setArchiving(true);
              }}
            >
              Archive
            </Button>
          )}
        </Group>
      </Group>

      <Tabs defaultValue="overview" keepMounted={false}>
        <Tabs.List>
          <Tabs.Tab value="overview">Overview</Tabs.Tab>
          <Tabs.Tab value="inventory">Inventory</Tabs.Tab>
          <Tabs.Tab value="software">Software</Tabs.Tab>
          <Tabs.Tab
            value="alerts"
            rightSection={device.alerts.open > 0 ? <AlertCount alerts={device.alerts} /> : null}
          >
            Alerts
          </Tabs.Tab>
          <Tabs.Tab value="patching">Patching</Tabs.Tab>
          <Tabs.Tab value="tasks">Tasks</Tabs.Tab>
          <Tabs.Tab value="remote-sessions">Remote Sessions</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="overview" pt="md">
          <Overview device={device} started={started} canManage={canManage} />
        </Tabs.Panel>
        <Tabs.Panel value="inventory" pt="md">
          <InventoryTab device={device.id} />
        </Tabs.Panel>
        <Tabs.Panel value="software" pt="md">
          <SoftwareTab device={device.id} />
        </Tabs.Panel>
        <Tabs.Panel value="alerts" pt="md">
          <AlertList deviceId={device.id} />
        </Tabs.Panel>
        <Tabs.Panel value="patching" pt="md">
          <DevicePatching device={device} started={started} />
        </Tabs.Panel>
        <Tabs.Panel value="tasks" pt="md">
          <DeviceTasks device={device} />
        </Tabs.Panel>
        <Tabs.Panel value="remote-sessions" pt="md">
          <Stack gap="xl">
            <RemoteSessions device={device} />
            <StoredCredentials device={device} />
          </Stack>
        </Tabs.Panel>
      </Tabs>

      <ArchiveDeviceModal
        device={device}
        opened={archiving}
        onClose={() => {
          setArchiving(false);
        }}
        onArchived={() => {
          void navigate({ to: "/devices" });
        }}
      />
    </Stack>
  );
}

/** Open alerts, how it is doing, and every fact. */
function Overview({
  device,
  started,
  canManage,
}: {
  device: DeviceView;
  started: number;
  canManage: boolean;
}) {
  return (
    <Stack gap="lg">
      {device.alerts.open > 0 && <OpenAlerts device={device} />}
      <DeviceCharts device={device} started={started} />
      <SimpleGrid cols={{ base: 1, lg: 2 }}>
        <Facts
          title="Device"
          rows={[
            ["Name", device.name],
            ["Friendly name", <FriendlyName key="friendly" device={device} />],
            ["Device type", deviceType(device)],
            [
              "OS",
              <Group key="os" gap="xs" wrap="nowrap">
                <OsIcon family={device.os_family} />
                <Text size="sm">{osText(device)}</Text>
              </Group>,
            ],
            ["Architecture", device.arch],
            ["Last user", device.last_user],
            ["Last restart", dateTime(device.last_restart)],
            ["Last address", device.last_ip],
            ["Clock", clockText(device.clock_offset)],
          ]}
        />
        <Facts
          title="Company, Site and Groups"
          rows={[
            [
              "Company",
              <Anchor
                key="company"
                size="sm"
                renderRoot={(props) => (
                  <Link
                    to="/companies/$shortId"
                    params={{ shortId: String(device.company.short_id) }}
                    {...props}
                  />
                )}
              >
                {device.company.name}
              </Anchor>,
            ],
            ["Site", canManage ? <SitePicker key="site" device={device} /> : device.site.name],
            ["Groups", <Groups key="groups" device={device.id} />],
            ["Added", dateTime(device.created_at)],
            ["Updated", dateTime(device.updated_at)],
            ...(device.archived_at === null
              ? []
              : [["Archived", dateTime(device.archived_at)] as [string, ReactNode]]),
          ]}
        />
        <Facts title="Package and Policies" rows={policyRows(device)} />
        <Facts title="Outpost Agent" rows={agentRows(device.agents.rmm)} />
        <Facts title="Outpost Remote Agent" rows={agentRows(device.agents.remote)} />
      </SimpleGrid>
    </Stack>
  );
}

/** The groups the device is in. */
function Groups({ device }: { device: string }) {
  const { data } = useQuery(groupsOfDeviceQueryOptions(device));
  if (data === undefined) return null;
  if (data.length === 0) return "None";
  return (
    <Group gap="xs">
      {data.map((g) => (
        <GroupLink key={g.id} of={g} />
      ))}
    </Group>
  );
}

/** The worst few of a device's open alerts; its Alerts tab has them all. */
function OpenAlerts({ device }: { device: DeviceView }) {
  const { data } = useQuery(
    alertPageQueryOptions({
      status: "open",
      device_id: device.id,
      q: "",
      // "critical" comes before "warning".
      sort: "severity",
      order: "asc",
      offset: 0,
      limit: 5,
    }),
  );
  if (data === undefined || data.items.length === 0) return null;
  const more = data.total - data.items.length;
  return (
    <Paper withBorder p="md" component="section" aria-label="Open Alerts">
      <Title order={2} size="h4" mb="xs">
        Open Alerts
      </Title>
      <Stack gap="xs">
        {data.items.map((a) => (
          <Group key={a.id} gap="sm" wrap="nowrap">
            <SeverityDot severity={a.severity} />
            <Text size="sm" fw={500}>
              {a.check}
            </Text>
            <Text size="sm" style={{ flex: 1, overflowWrap: "anywhere" }}>
              {a.message}
            </Text>
            <Text size="sm" c="dimmed" style={{ whiteSpace: "nowrap" }}>
              {dateTime(a.opened_at)}
            </Text>
          </Group>
        ))}
        {more > 0 && (
          <Text size="sm" c="dimmed">
            And {more} more, under Alerts.
          </Text>
        )}
      </Stack>
    </Paper>
  );
}

/** Which version of the policy an agent runs, against the current one. */
function runs(version: number | null, current: number): string {
  if (version === null) return "Not reported yet";
  return version === current ? "Up to date" : "An older version; it updates when connected";
}

function policyRows(device: DeviceView): [string, ReactNode][] {
  const { policy } = device;
  return [
    ["Package", <PackageLink key="package" of={policy.package} />],
    ["Assigned", policy.package_is_default ? "As the default" : `To the site ${device.site.name}`],
    ["Endpoint policy", <PolicyLink key="endpoint" policy={policy} />],
    [
      "Update policy",
      policy.updates === null ? "None" : <PolicyLink key="updates" policy={policy.updates} />,
    ],
    ["Version", String(policy.version)],
    ["Agent runs", runs(policy.rmm_version, policy.version)],
    ["Remote agent runs", runs(policy.remote_version, policy.version)],
    [
      "Remote access",
      policy.remote_access === null ? "Not reported yet" : policy.remote_access ? "On" : "Off",
    ],
  ];
}

/** The device's site; choosing another of the same company moves it there. */
function SitePicker({ device }: { device: DeviceView }) {
  const sites = useQuery(sitesQueryOptions(device.company.id));
  const move = useUpdateDevice();
  const options = (sites.data ?? [device.site]).map((s) => ({ value: s.id, label: s.name }));
  return (
    <Select
      size="xs"
      maw="20rem"
      aria-label="Site"
      data={options}
      value={device.site.id}
      allowDeselect={false}
      disabled={move.isPending}
      error={move.error?.message}
      onChange={(site) => {
        if (site !== null && site !== device.site.id) {
          move.mutate({ id: device.id, body: { site_id: site } });
        }
      }}
    />
  );
}
