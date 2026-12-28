// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Badge } from "@mantine/core";
import type { RunStatus } from "./queries";
import { STATUS, STATUS_COLOR } from "./words";

export function StatusBadge({ status }: { status: RunStatus }) {
  return (
    <Badge variant="light" color={STATUS_COLOR[status]} style={{ flex: "none" }}>
      {STATUS[status]}
    </Badge>
  );
}
