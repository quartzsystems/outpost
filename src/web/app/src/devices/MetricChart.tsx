// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ChartTooltip, LineChart } from "@mantine/charts";
import { Center, Group, Loader, Paper, Text, Title } from "@mantine/core";
import type { ReactNode } from "react";
import { CHART_COLORS } from "../theme";
import type { ChartRow } from "./metrics";
import { exactTime, tickLabel, timeTicks } from "./units";

const HEIGHT = "14rem";

/** A chart's frame: its title, the value now, and why it is empty if it is. */
export function ChartCard({
  title,
  now,
  loading,
  error,
  empty,
  children,
}: {
  title: string;
  /** The latest value, in words. */
  now?: string | undefined;
  loading: boolean;
  error: Error | null;
  /** Shown instead of the chart. */
  empty: string | null;
  children: ReactNode;
}) {
  const instead = error !== null ? `Could not be loaded. ${error.message}` : empty;
  return (
    <Paper withBorder p="md" component="section" aria-label={title}>
      <Group justify="space-between" mb="sm" wrap="nowrap">
        <Title order={2} size="h4">
          {title}
        </Title>
        {now !== undefined && instead === null && <Text size="sm">{now}</Text>}
      </Group>
      {loading ? (
        <Center h={HEIGHT}>
          <Loader size="sm" aria-label={`Loading ${title}`} />
        </Center>
      ) : instead !== null ? (
        <Center h={HEIGHT}>
          <Text size="sm" c="dimmed">
            {instead}
          </Text>
        </Center>
      ) : (
        children
      )}
    </Paper>
  );
}

/** One or two lines over time. */
export function TimeChart({
  rows,
  series,
  from,
  to,
  max,
  ticks,
  format,
}: {
  rows: ChartRow[];
  /** The names of the values in `rows` to draw. */
  series: readonly [string] | readonly [string, string];
  /** Milliseconds since 1970, as in `rows`. */
  from: number;
  to: number;
  /** The top of the scale; without, as high as the values. */
  max?: number | undefined;
  /** Where the scale has its lines; without, evenly. */
  ticks?: number[] | undefined;
  /** A value with its unit. */
  format: (value: number) => string;
}) {
  const lines = series.map((name, i) => ({
    name,
    color: CHART_COLORS[i] ?? CHART_COLORS[0],
  }));
  return (
    <LineChart
      h={HEIGHT}
      data={rows}
      dataKey="at"
      series={lines}
      curveType="linear"
      strokeWidth={2}
      withDots={false}
      activeDotProps={{ r: 4 }}
      connectNulls={false}
      withLegend={series.length > 1}
      gridAxis="x"
      strokeDasharray="0"
      valueFormatter={format}
      xAxisProps={{
        type: "number",
        scale: "time",
        domain: [from, to],
        allowDataOverflow: true,
        ticks: timeTicks(from, to),
        tickFormatter: (at: number) => tickLabel(at, to - from),
      }}
      yAxisProps={{
        domain: [0, max ?? "auto"],
        width: 72,
        tickCount: 5,
        ...(ticks !== undefined && { ticks }),
      }}
      lineProps={{ isAnimationActive: false }}
      tooltipAnimationDuration={0}
      tooltipProps={{
        content: ({ label, payload }) => (
          <ChartTooltip
            label={typeof label === "number" ? exactTime(label) : undefined}
            payload={payload}
            series={lines}
            valueFormatter={format}
          />
        ),
      }}
    />
  );
}
