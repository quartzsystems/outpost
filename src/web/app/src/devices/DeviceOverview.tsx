// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Grid, Group, Paper, Select, Stack, Text, Title } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { alertPageQueryOptions } from "../alerts/queries";
import { SeverityDot } from "../alerts/Severity";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { GroupLink } from "../groups/GroupLink";
import { groupsOfDeviceQueryOptions } from "../groups/queries";
import { RemoteDesktopState } from "../remote/RemoteDesktopState";
import { DeviceCharts } from "./DeviceCharts";
import { FactRows, type FactRow } from "./Facts";
import { FriendlyName } from "./FriendlyName";
import { HypervisorLink } from "./HypervisorLink";
import { hardwareQueryOptions, hypervisorQueryOptions, useSamples } from "./metrics";
import { OsIcon } from "./OsIcon";
import { useUpdateDevice, type DeviceView } from "./queries";
import { StatusDot } from "./StatusDot";
import { bytes } from "./units";
import { lastVolumes, Volumes, type Volume } from "./Volumes";
import { clockText, dateTime, deviceType, osText, statusText } from "./words";

/** What the device is on the left, how it is doing on the right. */
export function DeviceOverview({
  device,
  started,
  canManage,
}: {
  device: DeviceView;
  started: number;
  canManage: boolean;
}) {
  return (
    <Grid gap="lg">
      <Grid.Col span={{ base: 12, lg: 4 }}>
        <DeviceCard device={device} canManage={canManage} />
      </Grid.Col>
      <Grid.Col span={{ base: 12, lg: 8 }}>
        <Stack gap="lg">
          {device.alerts.open > 0 && <OpenAlerts device={device} />}
          <DeviceCharts device={device} started={started} />
        </Stack>
      </Grid.Col>
    </Grid>
  );
}

/** A part of the card under its small heading. */
function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Stack component="section" aria-label={title} gap={4}>
      <Title order={3} size="h6">
        {title}
      </Title>
      {children}
    </Stack>
  );
}

/** Several values, each on its own line; null when there are none. */
function lines(values: string[]): ReactNode {
  if (values.length === 0) return null;
  return values.map((v) => (
    <Text key={v} size="sm">
      {v}
    </Text>
  ));
}

function DeviceCard({ device, canManage }: { device: DeviceView; canManage: boolean }) {
  const hardware = useQuery(hardwareQueryOptions(device.id)).data?.hardware ?? null;
  const hypervisor = useQuery(hypervisorQueryOptions(device.id)).data?.hypervisor ?? null;
  const adapters = hardware?.adapters ?? [];
  const unique = (all: string[]) => [...new Set(all.filter((v) => v !== ""))];
  const clock = clockText(device.clock_offset);
  return (
    <Paper withBorder p="md" component="section" aria-label="Device">
      <Stack gap="lg">
        <Stack gap={4}>
          <Title order={2} size="h4">
            Device
          </Title>
          <FactRows
            rows={[
              ["Name", device.name],
              ["Friendly name", <FriendlyName key="friendly" device={device} />],
              [
                "Status",
                <Status
                  key="status"
                  agent={device.agents.rmm}
                  text={device.agents.rmm.online ? "Online" : "Offline"}
                />,
              ],
              ["Device type", deviceType(device)],
              ...(hypervisor === null
                ? []
                : [
                    ["Hypervisor", <HypervisorLink key="hypervisor" of={hypervisor} />] as FactRow,
                  ]),
              [
                "Operating system",
                <Group key="os" gap="xs" wrap="nowrap">
                  <OsIcon family={device.os_family} />
                  <Text size="sm">{osText(device)}</Text>
                </Group>,
              ],
              ["Last user", device.last_user],
              ["Last restart", dateTime(device.last_restart)],
              ["Last seen", dateTime(device.agents.rmm.last_seen_at)],
              // Only worth a line when it is wrong.
              ...(clock === null || clock === "Right" ? [] : [["Clock", clock] as FactRow]),
              ...(device.archived_at === null
                ? []
                : [["Archived", dateTime(device.archived_at)] as FactRow]),
              ...(device.archive_reason === null
                ? []
                : [["Archived because", device.archive_reason] as FactRow]),
            ]}
          />
        </Stack>
        <Part title="Company, Site and Groups">
          <FactRows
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
            ]}
          />
        </Part>
        <Part title="Hardware">
          <FactRows
            rows={[
              ["Model", hardware && [hardware.manufacturer, hardware.model].join(" ").trim()],
              ["Processor", hardware && hardware.cpu_model],
              ["Memory", hardware && hardware.memory_bytes > 0 ? bytes(hardware.memory_bytes) : null],
              ["Serial number", hardware && hardware.serial_number],
            ]}
          />
        </Part>
        <Part title="Network Addresses">
          <FactRows
            rows={[
              ["IP addresses", lines(unique(adapters.flatMap((a) => a.ip_addresses)))],
              ["MAC addresses", lines(unique(adapters.map((a) => a.hardware_address)))],
            ]}
          />
        </Part>
        <Part title="Storage">
          <Storage
            device={device.id}
            known={(hardware?.volumes ?? []).map((v) => ({
              name: v.name,
              used: v.used_bytes,
              total: v.size_bytes,
            }))}
          />
        </Part>
        <Part title="Outpost Agent">
          <AgentRows agent={device.agents.rmm} />
        </Part>
        <Part title="Outpost Remote Agent">
          <AgentRows
            agent={device.agents.remote}
            more={[["Remote desktop", <RemoteDesktopState key="desktop" device={device} />]]}
          />
        </Part>
      </Stack>
    </Paper>
  );
}

/** The volumes as measured just now, or as last known. */
function Storage({ device, known }: { device: string; known: Volume[] }) {
  const live = lastVolumes(useSamples(device));
  const volumes = live.length > 0 ? live : known;
  return volumes.length === 0 ? <Text size="sm">—</Text> : <Volumes volumes={volumes} />;
}

type Agent = DeviceView["agents"]["rmm"];

function Status({ agent, text }: { agent: Agent; text: string }) {
  return (
    <Group gap="xs" wrap="nowrap">
      <StatusDot agent={agent} />
      <Text size="sm">{text}</Text>
    </Group>
  );
}

function AgentRows({ agent, more = [] }: { agent: Agent; more?: FactRow[] }) {
  return (
    <FactRows
      rows={[
        ["Version", agent.version],
        ["Status", <Status key="status" agent={agent} text={statusText(agent)} />],
        ...more,
      ]}
    />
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
