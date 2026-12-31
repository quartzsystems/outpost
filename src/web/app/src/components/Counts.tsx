// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Text } from "@mantine/core";

const COUNT = new Intl.NumberFormat();

export function Count({ label, value }: { label: string; value: number }) {
  return (
    <Text size="sm" c="dimmed" style={{ whiteSpace: "nowrap" }}>
      {label}{" "}
      <Text span inherit fw={600} c="var(--mantine-color-text)">
        {COUNT.format(value)}
      </Text>
    </Text>
  );
}

/** Beside a list's title: how many there are, match and are selected. */
export function Counts({
  total,
  filtered,
  selected,
}: {
  total: number;
  filtered: number;
  selected: number;
}) {
  return (
    <Group gap="md" role="group" aria-label="Counts" aria-live="polite">
      <Count label="Total" value={total} />
      <Count label="Filtered" value={filtered} />
      <Count label="Selected" value={selected} />
    </Group>
  );
}
