// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Input, NumberInput, Select } from "@mantine/core";
import { useState } from "react";

const UNITS = [
  { value: "1", label: "Seconds" },
  { value: "60", label: "Minutes" },
  { value: "3600", label: "Hours" },
];

/** The largest unit that says `seconds` without a fraction. */
const unitOf = (seconds: number) =>
  seconds > 0 && seconds % 3600 === 0 ? 3600 : seconds > 0 && seconds % 60 === 0 ? 60 : 1;

/** A length of time, kept in seconds; null while none is entered. */
export function DurationInput({
  label,
  description,
  value,
  onChange,
  error,
  disabled,
}: {
  label: string;
  description?: string;
  value: number | null;
  onChange: (seconds: number | null) => void;
  error?: string | null;
  disabled?: boolean;
}) {
  const [unit, setUnit] = useState(() => unitOf(value ?? 60));
  // Set from outside to something the unit cannot say.
  const shown = value !== null && value % unit !== 0 ? unitOf(value) : unit;
  return (
    <Input.Wrapper label={label} description={description} error={error}>
      <Group gap="xs" wrap="nowrap" mt={4}>
        <NumberInput
          aria-label={label}
          min={0}
          allowDecimal={false}
          allowNegative={false}
          clampBehavior="none"
          w="7rem"
          disabled={disabled}
          error={error != null}
          value={value === null ? "" : value / shown}
          onChange={(v) => {
            setUnit(shown);
            onChange(typeof v === "number" ? v * shown : null);
          }}
        />
        <Select
          aria-label={`${label}, unit`}
          data={UNITS}
          allowDeselect={false}
          w="8rem"
          disabled={disabled}
          value={String(shown)}
          onChange={(v) => {
            const next = Number(v ?? 1);
            setUnit(next);
            if (value !== null) onChange((value / shown) * next);
          }}
        />
      </Group>
    </Input.Wrapper>
  );
}
