// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Update policies in words, and the settings a new one starts with.

import { dayLabel, WEEKDAYS } from "../schedules/words";
import type { UpdateRule, UpdateSchedule, UpdateSettings } from "./queries";

export type Classification = UpdateRule["classification"];
export type UpdateMode = UpdateRule["mode"];
export type Repeat = UpdateSchedule["repeat"];
type MonthWeek = Extract<Repeat, { kind: "monthly_on_weekday" }>["which"];

export const CLASSIFICATIONS: readonly { value: Classification; label: string; about?: string }[] =
  [
    { value: "security_updates", label: "Security Updates" },
    { value: "critical_updates", label: "Critical Updates" },
    { value: "updates", label: "Updates", about: "With definition updates and service packs" },
    { value: "drivers", label: "Drivers" },
    { value: "feature_packs", label: "Feature Packs" },
    { value: "update_rollups", label: "Update Rollups" },
    { value: "tools", label: "Tools" },
    {
      value: "feature_updates",
      label: "Feature Updates",
      about: "New versions of Windows, always on a schedule of their own",
    },
  ];

export const classificationLabel = (c: Classification) =>
  CLASSIFICATIONS.find((known) => known.value === c)?.label ?? c;

export const MODES: readonly { value: UpdateMode; label: string }[] = [
  { value: "do_not_deploy", label: "Do Not Deploy" },
  { value: "assessment_only", label: "Assessment Only" },
  { value: "deploy", label: "Deploy" },
];

export const MONTH_WEEKS: readonly { value: MonthWeek; label: string }[] = [
  { value: "first", label: "First" },
  { value: "second", label: "Second" },
  { value: "third", label: "Third" },
  { value: "fourth", label: "Fourth" },
  { value: "last", label: "Last" },
];

/** What a new update policy says, as the server's own defaults do. */
export function newUpdateSettings(servers: boolean): UpdateSettings {
  const at = (from: string, to: string): UpdateSchedule => ({
    repeat: servers ? { kind: "weekly", days: ["sunday"] } : { kind: "daily" },
    from,
    to,
  });
  const deployed: readonly Classification[] = [
    "security_updates",
    "critical_updates",
    "updates",
    "update_rollups",
  ];
  return {
    format: 1,
    automation: false,
    system: { user_can_check: true, auto_update: false, auto_reboot: false },
    rules: CLASSIFICATIONS.map(({ value }) => ({
      classification: value,
      mode: deployed.includes(value) ? "deploy" : "assessment_only",
      schedule: value === "feature_updates" ? at("01:00", "04:00") : null,
    })),
    download: { repeat: { kind: "daily" }, from: "20:00", to: "23:00" },
    install: at("01:00", "04:00"),
    reboot: { schedule: at("04:00", "05:00"), skip_while_signed_in: !servers },
  };
}

function list(items: readonly string[]): string {
  if (items.length < 2) return items.join("");
  return `${items.slice(0, -1).join(", ")} and ${items.at(-1) ?? ""}`;
}

function daysText(r: Repeat): string {
  switch (r.kind) {
    case "daily":
      return "Every day";
    case "weekly": {
      const days = WEEKDAYS.filter((d) => r.days.includes(d));
      return days.length === 7 ? "Every day" : `Every ${list(days.map(dayLabel))}`;
    }
    case "monthly_on_day":
      return r.day === 31
        ? "Every month on the last day"
        : `Every month on day ${String(r.day)}`;
    case "monthly_on_weekday": {
      const day = `${r.which} ${dayLabel(r.weekday)}`;
      const after =
        r.days_after === 0
          ? ""
          : ` plus ${String(r.days_after)} ${r.days_after === 1 ? "day" : "days"}`;
      return `Every month on the ${day}${after}`;
    }
  }
}

/** "Every Sunday, 01:00 to 04:00". */
export const updateScheduleText = (s: UpdateSchedule) =>
  `${daysText(s.repeat)}, ${s.from} to ${s.to}${s.to < s.from ? " the next day" : ""}`;

const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
const weekday = (d: Date) => WEEKDAYS[(d.getDay() + 6) % 7];
const daysIn = (d: Date) => new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();

function fallsOn(r: Repeat, date: Date): boolean {
  switch (r.kind) {
    case "daily":
      return true;
    case "weekly":
      return r.days.some((d) => d === weekday(date));
    case "monthly_on_day":
      return date.getDate() === Math.min(r.day, daysIn(date));
    case "monthly_on_weekday": {
      const d = addDays(date, -r.days_after);
      if (weekday(d) !== r.weekday) return false;
      if (r.which === "last") return d.getDate() + 7 > daysIn(d);
      const nth = MONTH_WEEKS.findIndex((w) => w.value === r.which);
      return Math.floor((d.getDate() - 1) / 7) === nth;
    }
  }
}

/** The next days a schedule starts on after `now`, both in local time. */
export function nextDays(s: UpdateSchedule, count: number, now = new Date()): Date[] {
  const clock = [now.getHours(), now.getMinutes()].map((n) => String(n).padStart(2, "0")).join(":");
  const found: Date[] = [];
  const first = s.from > clock ? 0 : 1;
  for (let n = first; n < 366 && found.length < count; n += 1) {
    const day = addDays(now, n);
    if (fallsOn(s.repeat, day)) found.push(day);
  }
  return found;
}
