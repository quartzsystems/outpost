// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Progress, Stack, Text } from "@mantine/core";
import { CHART_COLORS } from "../theme";
import type { Sample } from "./metrics";
import { bytes, percent } from "./units";

export interface Volume {
  name: string;
  /** Null while it has not been measured. */
  used: number | null;
  total: number;
}

/** Each volume with its size and a bar of how full it is. */
export function Volumes({ volumes }: { volumes: Volume[] }) {
  return (
    <Stack gap="md">
      {volumes.map((v) => {
        const share = v.used === null || v.total === 0 ? 0 : (v.used / v.total) * 100;
        return (
          <Stack key={v.name} gap={4}>
            <Group justify="space-between" gap="sm" wrap="nowrap">
              <Text size="sm" fw={500} truncate>
                {v.name}
              </Text>
              <Text size="sm" c="dimmed" style={{ whiteSpace: "nowrap" }}>
                {v.used === null
                  ? bytes(v.total)
                  : `${bytes(v.total - v.used)} free of ${bytes(v.total)}, ${percent(share)} used`}
              </Text>
            </Group>
            {v.used !== null && (
              <Progress
                value={share}
                color={CHART_COLORS[0]}
                aria-label={`${v.name}, ${percent(share)} used`}
              />
            )}
          </Stack>
        );
      })}
    </Stack>
  );
}

/** What a sample's volumes were last: those taken every second have none. */
export function lastVolumes(samples: Sample[]): Sample["volumes"] {
  return samples.filter((s) => s.volumes.length > 0).at(-1)?.volumes ?? [];
}
