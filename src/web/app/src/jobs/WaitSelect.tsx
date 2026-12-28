// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Select } from "@mantine/core";
import { durationText } from "../tasks/words";
import { WAITS } from "./words";

/** How long runs wait for devices that are offline; null: not at all. */
export function WaitSelect({
  value,
  onChange,
  disabled,
}: {
  value: number | null;
  onChange: (seconds: number | null) => void;
  disabled?: boolean;
}) {
  const now = value === null ? "online" : String(value);
  const known = WAITS.some((w) => w.value === now);
  return (
    <Select
      label="Wait for Offline Devices"
      allowDeselect={false}
      disabled={disabled}
      maw="20rem"
      data={known ? [...WAITS] : [...WAITS, { value: now, label: durationText(value ?? 0) }]}
      value={now}
      onChange={(v) => {
        onChange(v === null || v === "online" ? null : Number(v));
      }}
    />
  );
}
