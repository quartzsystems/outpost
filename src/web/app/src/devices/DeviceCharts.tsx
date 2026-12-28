// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Progress, SegmentedControl, SimpleGrid, Stack, Switch, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { CHART_COLORS } from "../theme";
import { ChartCard, TimeChart } from "./MetricChart";
import {
  historyQueryOptions,
  historyRows,
  LIVE_MS,
  useSamples,
  useWatch,
  withGaps,
  type ChartRow,
  type HistoryRange,
  type Range,
  type Sample,
} from "./metrics";
import type { DeviceView } from "./queries";
import { bytes, byteTicks, percent, rate } from "./units";

const RANGES: { value: Range; label: string }[] = [
  { value: "live", label: "Live" },
  { value: "1h", label: "1 hour" },
  { value: "24h", label: "24 hours" },
  { value: "7d", label: "7 days" },
  { value: "30d", label: "30 days" },
];

/** How a device is doing: CPU, memory, network and disk, live or over time. */
export function DeviceCharts({ device, started }: { device: DeviceView; started: number }) {
  const [range, setRange] = useState<Range>("live");
  const [fast, setFast] = useState(false);
  const live = range === "live";
  useWatch(device.id, started, live && device.archived_at === null, fast);
  return (
    <Stack gap="sm">
      <Group gap="md">
        <SegmentedControl
          size="xs"
          aria-label="Range"
          data={RANGES}
          value={range}
          onChange={(v) => {
            setRange(v);
          }}
        />
        {live && (
          <Switch
            size="xs"
            label="Every second"
            checked={fast}
            onChange={(e) => {
              setFast(e.currentTarget.checked);
            }}
          />
        )}
      </Group>
      <SimpleGrid cols={{ base: 1, lg: 2 }}>
        {live ? <Live device={device} /> : <History device={device} range={range} />}
      </SimpleGrid>
    </Stack>
  );
}

interface Volume {
  name: string;
  used: number;
  total: number;
}

function Volumes({ volumes }: { volumes: Volume[] }) {
  return (
    <Stack gap="md">
      {volumes.map((v) => {
        const share = v.total === 0 ? 0 : (v.used / v.total) * 100;
        return (
          <Stack key={v.name} gap={4}>
            <Group justify="space-between" gap="sm" wrap="nowrap">
              <Text size="sm" fw={500} truncate>
                {v.name}
              </Text>
              <Text size="sm" c="dimmed" style={{ whiteSpace: "nowrap" }}>
                {bytes(v.total - v.used)} free of {bytes(v.total)}, {percent(share)} used
              </Text>
            </Group>
            <Progress
              value={share}
              color={CHART_COLORS[0]}
              aria-label={`${v.name}, ${percent(share)} used`}
            />
          </Stack>
        );
      })}
    </Stack>
  );
}

/** What a sample's volumes were last: those taken every second have none. */
function lastVolumes(samples: Sample[]): Volume[] {
  return samples.filter((s) => s.volumes.length > 0).at(-1)?.volumes ?? [];
}

function Live({ device }: { device: DeviceView }) {
  const samples = useSamples(device.id);
  const last = samples.at(-1);
  const empty =
    samples.length > 0
      ? null
      : device.agents.rmm.online
        ? "Waiting for the first measurement…"
        : "The device is offline.";
  // The distance between samples, so that a pause shows as a gap.
  const rows = (row: (s: Sample) => Record<string, number>): ChartRow[] =>
    withGaps(
      samples.map((s) => ({ at: s.at, ...row(s) })),
      5000,
    );
  const to = last?.at ?? 0;
  const span = { from: Math.max(samples[0]?.at ?? 0, to - LIVE_MS), to };
  const volumes = lastVolumes(samples);
  const card = { loading: false, error: null, empty };
  return (
    <>
      <ChartCard title="CPU" now={last && percent(last.cpu_percent)} {...card}>
        <TimeChart
          rows={rows((s) => ({ CPU: s.cpu_percent }))}
          series={["CPU"]}
          max={100}
          format={percent}
          {...span}
        />
      </ChartCard>
      <ChartCard
        title="Memory"
        now={last && `${bytes(last.memory_used)} of ${bytes(last.memory_total)}`}
        {...card}
      >
        <TimeChart
          rows={rows((s) => ({ Memory: s.memory_used }))}
          series={["Memory"]}
          max={last?.memory_total}
          ticks={last && byteTicks(last.memory_total)}
          format={bytes}
          {...span}
        />
      </ChartCard>
      <ChartCard
        title="Network"
        now={last && `${rate(last.received)} in, ${rate(last.sent)} out`}
        {...card}
      >
        <TimeChart
          rows={rows((s) => ({ Received: s.received, Sent: s.sent }))}
          series={["Received", "Sent"]}
          format={rate}
          {...span}
        />
      </ChartCard>
      <ChartCard
        title="Disk"
        loading={false}
        error={null}
        empty={empty ?? (volumes.length === 0 ? "No volumes measured." : null)}
      >
        <Volumes volumes={volumes} />
      </ChartCard>
    </>
  );
}

const NOTHING = "Nothing was measured in this time.";

function History({ device, range }: { device: DeviceView; range: HistoryRange }) {
  const cpu = useQuery(historyQueryOptions(device.id, "cpu", range));
  const memory = useQuery(historyQueryOptions(device.id, "memory", range));
  const network = useQuery(historyQueryOptions(device.id, "network", range));
  const disk = useQuery(historyQueryOptions(device.id, "disk", range));
  const card = (q: typeof cpu) => ({
    loading: q.isPending,
    error: q.error,
    empty: q.data?.series.length === 0 ? NOTHING : null,
  });
  const span = (q: typeof cpu) => ({
    from: (q.data?.from ?? 0) * 1000,
    to: (q.data?.to ?? 0) * 1000,
  });
  const installed = memory.data?.series.find((s) => s.kind === "total")?.points.at(-1)?.value;

  // Each volume as it was last.
  const volumes = (disk.data?.series ?? [])
    .filter((s) => s.kind === "used")
    .map((s) => ({
      name: s.label,
      used: s.points.at(-1)?.value ?? 0,
      total:
        disk.data?.series.find((t) => t.kind === "total" && t.label === s.label)?.points.at(-1)
          ?.value ?? 0,
    }));
  return (
    <>
      <ChartCard title="CPU" {...card(cpu)}>
        {cpu.data !== undefined && (
          <TimeChart
            rows={historyRows(cpu.data, {
              average: "Average",
              maximum: "Maximum",
            })}
            series={["Average", "Maximum"]}
            max={100}
            format={percent}
            {...span(cpu)}
          />
        )}
      </ChartCard>
      <ChartCard title="Memory" {...card(memory)}>
        {memory.data !== undefined && (
          <TimeChart
            rows={historyRows(memory.data, {
              used: "Average",
              maximum: "Maximum",
            })}
            series={["Average", "Maximum"]}
            max={installed}
            ticks={installed === undefined ? undefined : byteTicks(installed)}
            format={bytes}
            {...span(memory)}
          />
        )}
      </ChartCard>
      <ChartCard title="Network" {...card(network)}>
        {network.data !== undefined && (
          <TimeChart
            rows={historyRows(network.data, {
              received: "Received",
              sent: "Sent",
            })}
            series={["Received", "Sent"]}
            format={rate}
            {...span(network)}
          />
        )}
      </ChartCard>
      <ChartCard title="Disk" {...card(disk)}>
        <Volumes volumes={volumes} />
      </ChartCard>
    </>
  );
}
