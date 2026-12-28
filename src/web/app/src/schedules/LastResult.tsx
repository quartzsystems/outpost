// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Text } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import { targetText } from "../jobs/words";
import type { ScheduledTask } from "./queries";

/** Where a scheduled task runs, in words. */
export const scheduledTargetText = (e: ScheduledTask) =>
  targetText(
    { target: e.target.kind, target_name: e.target_name },
    e.target.kind === "devices" ? e.target.device_ids.length : 0,
  );

/** How a firing went, as a link to its job. */
export function LastResult({ job }: { job: ScheduledTask["last_job"] }) {
  if (job === null) {
    return (
      <Text span size="sm" c="dimmed">
        —
      </Text>
    );
  }
  return (
    <Anchor
      size="sm"
      c={job.any_failed ? "red.5" : job.finished ? "teal" : "blue.4"}
      renderRoot={(props) => (
        <Link to="/task-history/$shortId" params={{ shortId: String(job.short_id) }} {...props} />
      )}
    >
      {job.any_failed ? "Failed" : job.finished ? "Succeeded" : "Running"}
    </Anchor>
  );
}
