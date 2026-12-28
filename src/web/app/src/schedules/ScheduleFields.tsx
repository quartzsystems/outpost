// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Chip, Group, NumberInput, Select, Stack, Text, TextInput } from "@mantine/core";
import type { When } from "./when";
import { dayLabel, timeZones, WEEKDAYS } from "./words";

const KINDS: { value: When["kind"]; label: string }[] = [
  { value: "once", label: "Once" },
  { value: "every", label: "Every so often" },
  { value: "daily", label: "Every day" },
  { value: "weekly", label: "Every week" },
  { value: "monthly", label: "Every month" },
];

/** When a scheduled task runs. */
export function ScheduleFields({
  value,
  onChange,
  disabled = false,
}: {
  value: When;
  onChange: (value: When) => void;
  disabled?: boolean;
}) {
  const set = (by: Partial<When>) => {
    onChange({ ...value, ...by });
  };
  const zones = timeZones();
  return (
    <Stack gap="sm">
      <Group gap="sm" align="flex-end">
        <Select
          label="When"
          allowDeselect={false}
          disabled={disabled}
          w="11rem"
          data={KINDS}
          value={value.kind}
          onChange={(kind) => {
            if (kind !== null) set({ kind });
          }}
        />
        {value.kind === "once" && (
          <TextInput
            type="date"
            label="Date"
            disabled={disabled}
            value={value.date}
            onChange={(e) => {
              set({ date: e.currentTarget.value });
            }}
          />
        )}
        {value.kind === "every" && (
          <>
            <NumberInput
              label="Every"
              w="7rem"
              min={1}
              allowDecimal={false}
              allowNegative={false}
              clampBehavior="none"
              disabled={disabled}
              value={value.every ?? ""}
              onChange={(v) => {
                set({ every: typeof v === "number" ? v : null });
              }}
            />
            <Select
              aria-label="Unit"
              w="8rem"
              allowDeselect={false}
              disabled={disabled}
              data={[
                { value: "minutes", label: "Minutes" },
                { value: "hours", label: "Hours" },
              ]}
              value={value.unit}
              onChange={(unit) => {
                if (unit !== null) set({ unit });
              }}
            />
          </>
        )}
        {value.kind === "monthly" && (
          <NumberInput
            label="Day"
            w="7rem"
            min={1}
            max={31}
            allowDecimal={false}
            allowNegative={false}
            clampBehavior="none"
            disabled={disabled}
            value={value.day ?? ""}
            onChange={(v) => {
              set({ day: typeof v === "number" ? v : null });
            }}
          />
        )}
        {value.kind !== "every" && (
          <TextInput
            type="time"
            label="Time"
            disabled={disabled}
            value={value.time}
            onChange={(e) => {
              set({ time: e.currentTarget.value });
            }}
          />
        )}
        <Select
          label="Time Zone"
          searchable
          allowDeselect={false}
          disabled={disabled}
          limit={100}
          w="16rem"
          data={zones.includes(value.zone) ? zones : [value.zone, ...zones]}
          value={value.zone}
          onChange={(zone) => {
            if (zone !== null) set({ zone });
          }}
        />
      </Group>
      {value.kind === "weekly" && (
        <Chip.Group
          multiple
          value={[...value.days]}
          onChange={(days) => {
            set({ days });
          }}
        >
          <Group gap="xs" role="group" aria-label="Days">
            {WEEKDAYS.map((d) => (
              <Chip key={d} value={d} size="xs" disabled={disabled}>
                {dayLabel(d)}
              </Chip>
            ))}
          </Group>
        </Chip.Group>
      )}
      {value.kind === "monthly" && (value.day ?? 0) > 28 && (
        <Text size="sm" c="dimmed">
          In a month without that day it runs on the last one.
        </Text>
      )}
    </Stack>
  );
}
