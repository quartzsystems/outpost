// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { Schedule, Weekday } from "./queries";

export const WEEKDAYS: readonly Weekday[] = [
  "monday",
  "tuesday",
  "wednesday",
  "thursday",
  "friday",
  "saturday",
  "sunday",
];

export const dayLabel = (d: Weekday) => d.charAt(0).toUpperCase() + d.slice(1);

/** The browser's own time zone. */
export const ownTimeZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

/** Every time zone the browser knows. */
export function timeZones(): string[] {
  const all = Intl.supportedValuesOf("timeZone");
  return all.includes("UTC") ? all : ["UTC", ...all];
}

/** "Eastern", "Central European", "UTC": a zone as people say it. */
export function zoneText(zone: string): string {
  if (zone === "UTC" || zone === "Etc/UTC") return "UTC";
  try {
    const name = new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "longGeneric" })
      .formatToParts(new Date())
      .find((p) => p.type === "timeZoneName")?.value;
    // One without a name of its own is given as an offset.
    if (name === undefined || /^GMT/.test(name)) return zone.replaceAll("_", " ");
    return name.replace(/ (Standard )?Time$/, "");
  } catch {
    return zone;
  }
}

const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });

function ordinal(n: number): string {
  const teen = n % 100 >= 11 && n % 100 <= 13;
  const ending = teen ? "th" : (["th", "st", "nd", "rd"][n % 10] ?? "th");
  return `${String(n)}${ending}`;
}

function list(items: readonly string[]): string {
  if (items.length < 2) return items.join("");
  return `${items.slice(0, -1).join(", ")} and ${items.at(-1) ?? ""}`;
}

/** "Every day at 02:00 Eastern". */
export function scheduleText(s: Schedule, zone: string): string {
  const at = (time: string) => `at ${time.slice(0, 5)} ${zoneText(zone)}`;
  switch (s.kind) {
    case "once": {
      const [date = "", time = ""] = s.at.split("T");
      return `Once on ${DATE.format(new Date(`${date}T00:00:00Z`))} ${at(time)}`;
    }
    case "every": {
      const unit = s.unit === "minutes" ? "minute" : "hour";
      return s.every === 1 ? `Every ${unit}` : `Every ${String(s.every)} ${unit}s`;
    }
    case "daily":
      return `Every day ${at(s.time)}`;
    case "weekly": {
      const days = WEEKDAYS.filter((d) => s.days.includes(d));
      if (days.length === 7) return `Every day ${at(s.time)}`;
      if (days.join() === WEEKDAYS.slice(0, 5).join()) return `Every weekday ${at(s.time)}`;
      return `Every ${list(days.map(dayLabel))} ${at(s.time)}`;
    }
    case "monthly":
      return s.day === 31
        ? `Every month on the last day ${at(s.time)}`
        : `Every month on the ${ordinal(s.day)} ${at(s.time)}`;
  }
}
