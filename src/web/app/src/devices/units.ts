// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Amounts and times in words.

/** A number with one decimal below 100: "3.1", "237". */
function short(n: number): string {
  return n >= 99.95 ? n.toFixed(0) : n.toFixed(1);
}

/** "3.1 GB", "1.8 TB"; of 1024s, as the checks count. */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let unit = 0;
  while (n >= 1000 && unit < units.length - 1) {
    n /= 1024;
    unit += 1;
  }
  return `${unit === 0 ? n.toFixed(0) : short(n)} ${units[unit] ?? ""}`;
}

/** "1.2 MB/s"; of 1000s, as networks count. */
export function rate(n: number): string {
  const units = ["B/s", "kB/s", "MB/s", "GB/s"];
  let unit = 0;
  while (n >= 1000 && unit < units.length - 1) {
    n /= 1000;
    unit += 1;
  }
  return `${unit === 0 ? n.toFixed(0) : short(n)} ${units[unit] ?? ""}`;
}

export function percent(n: number): string {
  return `${n >= 10 || n === 0 ? n.toFixed(0) : n.toFixed(1)}%`;
}

/** Amounts of memory for a scale up to `max`: 0, 4, 8 and 12 GB for 15.8 GB. */
export function byteTicks(max: number): number[] {
  const step = 2 ** Math.ceil(Math.log2(Math.max(max, 1) / 4));
  const ticks: number[] = [];
  for (let n = 0; n <= max; n += step) ticks.push(n);
  return ticks;
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** "12 d 4 h", "4 h 10 min" or "3 min", of milliseconds. */
export function duration(ms: number): string {
  const [days, hours, minutes] = [
    Math.floor(ms / DAY),
    Math.floor((ms % DAY) / HOUR),
    Math.floor((ms % HOUR) / MINUTE),
  ];
  if (days > 0) return `${String(days)} d ${String(hours)} h`;
  if (hours > 0) return `${String(hours)} h ${String(minutes)} min`;
  return `${String(minutes)} min`;
}

/** What may lie between two ticks of a time axis. */
const STEPS = [
  MINUTE,
  2 * MINUTE,
  5 * MINUTE,
  10 * MINUTE,
  15 * MINUTE,
  30 * MINUTE,
  HOUR,
  2 * HOUR,
  4 * HOUR,
  6 * HOUR,
  12 * HOUR,
  DAY,
  2 * DAY,
  5 * DAY,
  7 * DAY,
];

/** At most seven round times, by the user's clock, from `from` to `to`. */
export function timeTicks(from: number, to: number): number[] {
  const step = STEPS.find((s) => (to - from) / s <= 7) ?? 7 * DAY;
  const offset = new Date(from).getTimezoneOffset() * MINUTE;
  const ticks: number[] = [];
  for (let t = Math.ceil((from - offset) / step) * step + offset; t <= to; t += step) ticks.push(t);
  return ticks;
}

const TIME = new Intl.DateTimeFormat(undefined, { timeStyle: "short" });
const DATE = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
});

/** A tick's label: the time, or the date where a chart spans days. */
export function tickLabel(at: number, span: number): string {
  return (span > 2 * DAY ? DATE : TIME).format(at);
}

const EXACT = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "medium",
});

export function exactTime(at: number): string {
  return EXACT.format(at);
}
