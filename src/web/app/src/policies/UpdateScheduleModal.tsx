// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Chip,
  Group,
  Modal,
  NumberInput,
  Select,
  Stack,
  Text,
  TextInput,
} from "@mantine/core";
import { useState } from "react";
import { dayLabel, WEEKDAYS } from "../schedules/words";
import type { UpdateSchedule } from "./queries";
import { MONTH_WEEKS, nextDays, updateScheduleText, type Repeat } from "./updateWords";

const REPEATS: { value: Repeat["kind"]; label: string }[] = [
  { value: "daily", label: "Every day" },
  { value: "weekly", label: "Every week" },
  { value: "monthly_on_day", label: "Every month, on a day" },
  { value: "monthly_on_weekday", label: "Every month, on a weekday" },
];

const START: Record<Repeat["kind"], Repeat> = {
  daily: { kind: "daily" },
  weekly: { kind: "weekly", days: ["sunday"] },
  monthly_on_day: { kind: "monthly_on_day", day: 1 },
  monthly_on_weekday: {
    kind: "monthly_on_weekday",
    which: "second",
    weekday: "tuesday",
    days_after: 0,
  },
};

/** What is wrong with a schedule, if anything. */
function problem(s: UpdateSchedule): string | null {
  if (s.from === "" || s.to === "") return "Enter both times.";
  if (s.from === s.to) return "It must end at another time than it starts.";
  if (s.repeat.kind === "weekly" && s.repeat.days.length === 0) return "Choose at least one day.";
  return null;
}

const DAY = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });

/** Changes when something is due; closed while there is no schedule. */
export function UpdateScheduleModal({
  title,
  schedule,
  onClose,
  onDone,
}: {
  title: string;
  schedule: UpdateSchedule | null;
  onClose: () => void;
  onDone: (schedule: UpdateSchedule) => void;
}) {
  return (
    <Modal opened={schedule !== null} onClose={onClose} title={title} size="lg" centered>
      {schedule !== null && <Fields initial={schedule} onClose={onClose} onDone={onDone} />}
    </Modal>
  );
}

function Fields({
  initial,
  onClose,
  onDone,
}: {
  initial: UpdateSchedule;
  onClose: () => void;
  onDone: (schedule: UpdateSchedule) => void;
}) {
  const [value, setValue] = useState(initial);
  const { repeat } = value;
  const wrong = problem(value);
  const setRepeat = (next: Repeat) => {
    setValue({ ...value, repeat: next });
  };
  return (
    <Stack gap="md">
      <Group gap="sm" align="flex-end">
        <Select
          label="Repeats"
          data={REPEATS}
          allowDeselect={false}
          w="15rem"
          value={repeat.kind}
          onChange={(kind) => {
            if (kind !== null) setRepeat(START[kind]);
          }}
        />
        {repeat.kind === "monthly_on_day" && (
          <NumberInput
            label="Day"
            w="6rem"
            min={1}
            max={31}
            allowDecimal={false}
            value={repeat.day}
            onChange={(day) => {
              if (typeof day === "number" && day >= 1 && day <= 31) setRepeat({ ...repeat, day });
            }}
          />
        )}
        {repeat.kind === "monthly_on_weekday" && (
          <>
            <Select
              label="Week"
              data={MONTH_WEEKS}
              allowDeselect={false}
              w="7rem"
              value={repeat.which}
              onChange={(which) => {
                if (which !== null) setRepeat({ ...repeat, which });
              }}
            />
            <Select
              label="Weekday"
              data={WEEKDAYS.map((d) => ({ value: d, label: dayLabel(d) }))}
              allowDeselect={false}
              w="9rem"
              value={repeat.weekday}
              onChange={(weekday) => {
                if (weekday !== null) setRepeat({ ...repeat, weekday });
              }}
            />
            <NumberInput
              label="Days After"
              w="7rem"
              min={0}
              max={27}
              allowDecimal={false}
              value={repeat.days_after}
              onChange={(days_after) => {
                if (typeof days_after === "number" && days_after >= 0 && days_after <= 27) {
                  setRepeat({ ...repeat, days_after });
                }
              }}
            />
          </>
        )}
      </Group>
      {repeat.kind === "weekly" && (
        <Chip.Group
          multiple
          value={repeat.days}
          onChange={(days) => {
            setRepeat({ kind: "weekly", days: WEEKDAYS.filter((d) => days.includes(d)) });
          }}
        >
          <Group gap="xs" role="group" aria-label="Days">
            {WEEKDAYS.map((d) => (
              <Chip key={d} value={d} size="xs">
                {dayLabel(d)}
              </Chip>
            ))}
          </Group>
        </Chip.Group>
      )}
      <Group gap="sm">
        <TextInput
          type="time"
          label="From"
          value={value.from}
          onChange={(e) => {
            setValue({ ...value, from: e.currentTarget.value });
          }}
        />
        <TextInput
          type="time"
          label="To"
          value={value.to}
          onChange={(e) => {
            setValue({ ...value, to: e.currentTarget.value });
          }}
        />
      </Group>
      <Text size="sm" c="dimmed">
        In each device&rsquo;s local time. Nothing new starts once the time is over; a device that
        is off all along waits for the next.
      </Text>
      {wrong === null ? (
        <Text size="sm">
          {updateScheduleText(value)}. Next: {nextDays(value, 3).map((d) => DAY.format(d)).join("; ")}.
        </Text>
      ) : (
        <Text size="sm" c="red">
          {wrong}
        </Text>
      )}
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={wrong !== null}
          onClick={() => {
            onDone(value);
          }}
        >
          Done
        </Button>
      </Group>
    </Stack>
  );
}
