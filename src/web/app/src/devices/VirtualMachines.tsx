// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Anchor,
  Box,
  Center,
  Group,
  Loader,
  Select,
  Stack,
  Text,
  TextInput,
} from "@mantine/core";
import { IconAlertCircle, IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import type { Schemas } from "../api/client";
import { Count } from "../components/Counts";
import { DataTable, type Column } from "../components/DataTable";
import { guestsQueryOptions } from "./metrics";
import { StatusDot } from "./StatusDot";
import { bytes, duration } from "./units";
import { dateTime } from "./words";

type Guest = Schemas["GuestView"];
type State = Schemas["GuestStateView"];

const STATE: Record<State, { label: string; color: string }> = {
  running: { label: "Running", color: "green.6" },
  stopped: { label: "Stopped", color: "gray.6" },
  paused: { label: "Paused", color: "yellow.6" },
  saved: { label: "Saved", color: "blue.6" },
  other: { label: "Other", color: "orange.6" },
};
const STATES = Object.keys(STATE) as State[];
const KIND: Record<Guest["kind"], string> = {
  virtual_machine: "Virtual Machine",
  container: "Container",
};

/** In the hypervisor's own word where there is no other. */
function stateText(g: Guest): string {
  if (g.state !== "other" || g.state_word === "") return STATE[g.state].label;
  return g.state_word.charAt(0).toUpperCase() + g.state_word.slice(1);
}

const uptime = (g: Guest) =>
  g.started_at === null ? null : Math.max(0, Date.now() - new Date(g.started_at).getTime());

/** Its name, which leads to the device that it is. */
function Name({ guest: { name, device } }: { guest: Guest }) {
  if (device === null) return name;
  return (
    <Group gap="xs" wrap="nowrap">
      <StatusDot agent={device.agent} alerts={device.open_alerts} />
      <Anchor
        size="sm"
        truncate
        renderRoot={(props) => (
          <Link to="/devices/$shortId" params={{ shortId: String(device.short_id) }} {...props} />
        )}
      >
        {name}
      </Anchor>
    </Group>
  );
}

const amount = (n: number) => (n === 0 ? "—" : bytes(n));

const COLUMNS: Column<Guest>[] = [
  {
    key: "name",
    header: "Name",
    sortValue: (g) => g.name,
    render: (g) => <Name guest={g} />,
  },
  {
    key: "state",
    header: "State",
    width: "8rem",
    sortValue: stateText,
    render: (g) => (
      <Group gap="xs" wrap="nowrap">
        <Box
          aria-hidden
          w="0.625rem"
          h="0.625rem"
          bdrs="50%"
          bg={STATE[g.state].color}
          style={{ flex: "none" }}
        />
        <Text size="sm">{stateText(g)}</Text>
      </Group>
    ),
  },
  {
    key: "kind",
    header: "Kind",
    width: "9rem",
    sortValue: (g) => KIND[g.kind],
    render: (g) => KIND[g.kind],
  },
  {
    key: "processors",
    header: "Processors",
    width: "7rem",
    sortValue: (g) => g.processors,
    render: (g) => (g.processors === 0 ? "—" : g.processors),
  },
  {
    key: "memory",
    header: "Memory",
    width: "11rem",
    sortValue: (g) => g.memory_bytes,
    render: (g) =>
      g.memory_used_bytes === null
        ? amount(g.memory_bytes)
        : `${bytes(g.memory_used_bytes)} of ${bytes(g.memory_bytes)}`,
  },
  {
    key: "storage",
    header: "Storage",
    width: "7rem",
    sortValue: (g) => g.storage_bytes,
    render: (g) => amount(g.storage_bytes),
  },
  {
    key: "uptime",
    header: "Uptime",
    width: "8rem",
    sortValue: (g) => uptime(g) ?? -1,
    render: (g) => {
      const up = uptime(g);
      return up === null ? "—" : duration(up);
    },
  },
  {
    key: "os",
    header: "Operating System",
    sortValue: (g) => g.os,
    render: (g) => (g.os === "" ? "—" : g.os),
  },
];

/** What runs on a hypervisor, as that says. */
export function VirtualMachinesTab({ device }: { device: string }) {
  const { data, error } = useQuery(guestsQueryOptions(device));
  const [search, setSearch] = useState("");
  const [state, setState] = useState<State | null>(null);
  if (error !== null) {
    return (
      <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
        The virtual machines could not be loaded. {error.message}
      </Alert>
    );
  }
  if (data === undefined) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading virtual machines" />
      </Center>
    );
  }
  if (data.reported_at === null) {
    return (
      <Text size="sm" c="dimmed">
        The device has not reported this yet.
      </Text>
    );
  }
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const rows = data.items.filter(
    (g) =>
      (state === null || g.state === state) &&
      words.every((w) => g.name.toLowerCase().includes(w)),
  );
  const count = (of: State) => data.items.filter((g) => g.state === of).length;
  return (
    <Stack gap="md">
      <Group gap="md" role="group" aria-label="Counts" aria-live="polite">
        <Count label="Total" value={data.items.length} />
        <Count label="Running" value={count("running")} />
        <Count label="Stopped" value={count("stopped")} />
      </Group>
      <Group gap="sm">
        <TextInput
          aria-label="Search virtual machines"
          placeholder="Search by name"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
          }}
          w="20rem"
        />
        <Select
          aria-label="State"
          placeholder="Any state"
          clearable
          w="10rem"
          data={STATES.map((s) => ({ value: s, label: STATE[s].label }))}
          value={state}
          onChange={setState}
        />
      </Group>
      {rows.length > 0 ? (
        <DataTable
          id="virtual-machines"
          label="Virtual Machines"
          columns={COLUMNS}
          rows={rows}
          rowKey={(g) => `${g.kind} ${g.id}`}
          defaultSort={{ key: "name", direction: "asc" }}
          minWidth="60rem"
        />
      ) : (
        <Text size="sm" c="dimmed">
          {data.items.length === 0 ? "There are no virtual machines." : "None match."}
        </Text>
      )}
      <Text size="sm" c="dimmed">
        Last reported {dateTime(data.reported_at)}
      </Text>
    </Stack>
  );
}
