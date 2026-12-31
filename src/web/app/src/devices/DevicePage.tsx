// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Badge, Button, Center, Group, Loader, Stack, Tabs, Title } from "@mantine/core";
import { IconAlertCircle, IconArchive, IconTrash } from "@tabler/icons-react";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { AlertList } from "../alerts/AlertList";
import { AlertCount } from "../alerts/Severity";
import { ApiProblem } from "../api/problem";
import { useCan } from "../auth/guards";
import { usePageTitle } from "../components/usePageTitle";
import { DeviceTasks } from "../jobs/DeviceTasks";
import { DevicePatching } from "../patching/DevicePatching";
import { RemoteSessions } from "../remote/RemoteSessions";
import { StoredCredentials } from "../remote/StoredCredentials";
import { ArchiveDeviceModal } from "./ArchiveDeviceModal";
import { useCurrentDevice } from "./currentDevice";
import { DeviceOverview } from "./DeviceOverview";
import { DeviceSettings } from "./DeviceSettings";
import { InventoryTab, SoftwareTab } from "./Inventory";
import type { DeviceView } from "./queries";
import { RemoteMenu } from "./RemoteMenu";
import { Connected, StatusDot } from "./StatusDot";
import { UninstallModal, UninstallNotice } from "./Uninstall";
import { useDeviceEvents } from "./useDeviceEvents";
import { VirtualMachinesTab } from "./VirtualMachines";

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

function Device({ device, started }: { device: DeviceView; started: number }) {
  const navigate = useNavigate();
  const mayManage = useCan("devices.manage");
  const canManage = mayManage && device.archived_at === null;
  const [archiving, setArchiving] = useState(false);
  const [uninstalling, setUninstalling] = useState(false);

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
          {canManage && device.uninstall?.state !== "pending" && (
            <Button
              variant="default"
              leftSection={<IconTrash aria-hidden size="1rem" />}
              onClick={() => {
                setUninstalling(true);
              }}
            >
              Uninstall Agent
            </Button>
          )}
        </Group>
      </Group>

      <UninstallNotice device={device} canManage={canManage} />

      <Tabs defaultValue="overview" keepMounted={false}>
        <Tabs.List>
          <Tabs.Tab value="overview">Overview</Tabs.Tab>
          <Tabs.Tab value="inventory">Inventory</Tabs.Tab>
          <Tabs.Tab value="software">Software</Tabs.Tab>
          {device.device_type === "hypervisor" && (
            <Tabs.Tab value="virtual-machines">Virtual Machines</Tabs.Tab>
          )}
          <Tabs.Tab
            value="alerts"
            rightSection={device.alerts.open > 0 ? <AlertCount alerts={device.alerts} /> : null}
          >
            Alerts
          </Tabs.Tab>
          <Tabs.Tab value="patching">Patching</Tabs.Tab>
          <Tabs.Tab value="tasks">Tasks</Tabs.Tab>
          <Tabs.Tab value="remote-sessions">Remote Sessions</Tabs.Tab>
          <Tabs.Tab value="settings">Settings</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="overview" pt="md">
          <DeviceOverview device={device} started={started} canManage={canManage} />
        </Tabs.Panel>
        <Tabs.Panel value="inventory" pt="md">
          <InventoryTab device={device.id} />
        </Tabs.Panel>
        <Tabs.Panel value="software" pt="md">
          <SoftwareTab device={device.id} />
        </Tabs.Panel>
        {device.device_type === "hypervisor" && (
          <Tabs.Panel value="virtual-machines" pt="md">
            <VirtualMachinesTab device={device.id} />
          </Tabs.Panel>
        )}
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
        <Tabs.Panel value="settings" pt="md">
          <DeviceSettings device={device} />
        </Tabs.Panel>
      </Tabs>

      <UninstallModal
        devices={[device]}
        opened={uninstalling}
        onClose={() => {
          setUninstalling(false);
        }}
      />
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
