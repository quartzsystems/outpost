// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import type { TaskSystem } from "../tasks/queries";
import { SYSTEM } from "../tasks/words";
import { previewQueryOptions, type Target } from "./queries";
import { summaryText } from "./words";

/** One line on where a task will run, before it does. */
export function Summary({
  task,
  systems,
  target,
  waits,
}: {
  task: string | null;
  systems: readonly TaskSystem[];
  target: Target | null;
  waits: boolean;
}) {
  const preview = useQuery(previewQueryOptions(task, target));
  if (task === null || target === null) return null;
  return (
    <Text size="sm" role="status" c={preview.isError ? "var(--mantine-color-error)" : undefined}>
      {preview.isError
        ? preview.error.message
        : preview.data === undefined
          ? "Looking up the devices…"
          : summaryText(preview.data, waits, systems.map((s) => SYSTEM[s]).join(" or "))}
    </Text>
  );
}
