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
  Table,
  Text,
  Title,
} from "@mantine/core";
import { IconAlertCircle, IconArchive } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link, useNavigate, useParams } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { usePageTitle } from "../components/usePageTitle";
import { ArchiveDeviceModal } from "./ArchiveDeviceModal";
import { FriendlyName } from "./FriendlyName";
import { OsIcon } from "./OsIcon";
import { deviceQueryOptions, useUpdateDevice, type DeviceView } from "./queries";
import { StatusDot } from "./StatusDot";
import { useDeviceEvents } from "./useDeviceEvents";
import { dateTime, deviceType, osText, statusText } from "./words";

/** The device of the page being shown, from the address. */
function useCurrentDevice() {
  const { shortId } = useParams({ strict: false });
  return useQuery(deviceQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a device: its name. */
export function DeviceCrumb(): string {
  return useCurrentDevice().data?.name ?? "Device";
}

/** Everything known about one device. */
export function DevicePage() {
  useDeviceEvents();
  const { data: device, error } = useCurrentDevice();
  usePageTitle(device?.name ?? "Device");
  if (device !== undefined) return <Device device={device} />;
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

function Facts({ title, rows }: { title: string; rows: [string, ReactNode][] }) {
  return (
    <Paper withBorder p="md" component="section" aria-label={title}>
      <Title order={2} size="h4" mb="xs">
        {title}
      </Title>
      <Table layout="fixed" withRowBorders={false} verticalSpacing={6} horizontalSpacing={0}>
        <Table.Tbody>
          {rows.map(([name, value]) => (
            <Table.Tr key={name}>
              <Table.Th w="9rem" fw={400} c="dimmed">
                {name}
              </Table.Th>
              <Table.Td style={{ overflowWrap: "anywhere" }}>{value ?? "—"}</Table.Td>
            </Table.Tr>
          ))}
        </Table.Tbody>
      </Table>
    </Paper>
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

function Device({ device }: { device: DeviceView }) {
  const navigate = useNavigate();
  const mayManage = useCan("devices.manage");
  const canManage = mayManage && device.archived_at === null;
  const [archiving, setArchiving] = useState(false);

  return (
    <Stack gap="lg">
      <Group justify="space-between">
        <Group gap="sm" wrap="nowrap" miw={0}>
          <StatusDot agent={device.agents.rmm} />
          <Title order={1} style={{ overflowWrap: "anywhere" }}>
            {device.name}
          </Title>
          {device.archived_at !== null && (
            <Badge color="gray" variant="light">
              Archived
            </Badge>
          )}
        </Group>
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
          ]}
        />
        <Facts
          title="Company and Site"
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
            ["Added", dateTime(device.created_at)],
            ["Updated", dateTime(device.updated_at)],
            ...(device.archived_at === null
              ? []
              : [["Archived", dateTime(device.archived_at)] as [string, ReactNode]]),
          ]}
        />
        <Facts title="Outpost Agent" rows={agentRows(device.agents.rmm)} />
        <Facts title="Outpost Remote Agent" rows={agentRows(device.agents.remote)} />
      </SimpleGrid>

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
