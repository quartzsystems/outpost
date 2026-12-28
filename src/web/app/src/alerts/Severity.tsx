// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Badge, Box, Tooltip } from "@mantine/core";
import type { Severity } from "./queries";

export const SEVERITY: Record<Severity, { label: string; dot: string; badge: string }> = {
  critical: { label: "Critical", dot: "red.6", badge: "red" },
  warning: { label: "Warning", dot: "yellow.5", badge: "yellow" },
};

/** A red dot for critical, a yellow one for a warning; the tooltip says which. */
export function SeverityDot({ severity }: { severity: Severity }) {
  const { label, dot } = SEVERITY[severity];
  return (
    <Tooltip label={label} openDelay={200}>
      <Box
        role="img"
        aria-label={label}
        w="0.625rem"
        h="0.625rem"
        bdrs="50%"
        bg={dot}
        style={{ flex: "none" }}
      />
    </Tooltip>
  );
}

/** How many alerts are open, colored by the worst; nothing for none. */
export function AlertCount({ alerts }: { alerts: { open: number; worst: Severity | null } }) {
  if (alerts.open === 0 || alerts.worst === null) return null;
  const { label, badge } = SEVERITY[alerts.worst];
  return (
    <Badge
      variant="light"
      color={badge}
      aria-label={`${String(alerts.open)} open, worst: ${label}`}
    >
      {alerts.open}
    </Badge>
  );
}
