// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { Schedule, Weekday } from "./queries";

/** What the schedule fields hold: every choice, whichever is chosen. */
export interface When {
  kind: Schedule["kind"];
  date: string;
  time: string;
  every: number | null;
  unit: "minutes" | "hours";
  days: readonly Weekday[];
  day: number | null;
  zone: string;
}

const two = (n: number) => String(n).padStart(2, "0");

/** Today's date as `2026-03-01`, where the browser is. */
export const today = (now = new Date()) =>
  `${String(now.getFullYear())}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;

export const newWhen = (zone: string): When => ({
  kind: "daily",
  date: today(),
  time: "02:00",
  every: 1,
  unit: "hours",
  days: ["monday"],
  day: 1,
  zone,
});

export function whenOf(s: Schedule, zone: string): When {
  const base = newWhen(zone);
  switch (s.kind) {
    case "once": {
      const [date = "", time = ""] = s.at.split("T");
      return { ...base, kind: "once", date, time: time.slice(0, 5) };
    }
    case "every":
      return { ...base, kind: "every", every: s.every, unit: s.unit };
    case "daily":
      return { ...base, kind: "daily", time: s.time.slice(0, 5) };
    case "weekly":
      return { ...base, kind: "weekly", days: s.days, time: s.time.slice(0, 5) };
    case "monthly":
      return { ...base, kind: "monthly", day: s.day, time: s.time.slice(0, 5) };
  }
}

/** The schedule, or what is still wrong with it. */
export function scheduleOf(w: When): Schedule | string {
  if (w.kind === "every") {
    if (w.every === null || w.every < 1) return "Enter how often.";
    if (w.unit === "minutes" && w.every < 5) return "Enter at least 5 minutes.";
    return { kind: "every", every: w.every, unit: w.unit };
  }
  if (!/^\d\d:\d\d$/.test(w.time)) return "Enter a time.";
  switch (w.kind) {
    case "once":
      return /^\d{4}-\d\d-\d\d$/.test(w.date)
        ? { kind: "once", at: `${w.date}T${w.time}` }
        : "Enter a date.";
    case "daily":
      return { kind: "daily", time: w.time };
    case "weekly":
      return w.days.length === 0
        ? "Choose at least one day."
        : { kind: "weekly", days: [...w.days], time: w.time };
    case "monthly":
      return w.day === null || w.day < 1 || w.day > 31
        ? "Enter a day from 1 to 31."
        : { kind: "monthly", day: w.day, time: w.time };
  }
}
