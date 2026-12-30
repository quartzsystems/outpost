// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Text, Tooltip } from "@mantine/core";

const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const EXACT = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });

/** A date; the exact time shows on hover. */
export function DateText({ iso }: { iso: string }) {
  const at = new Date(iso);
  return (
    <Tooltip label={EXACT.format(at)} openDelay={200}>
      <Text span size="sm">
        <time dateTime={iso}>{DATE.format(at)}</time>
      </Text>
    </Tooltip>
  );
}
