// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The time ranges the histories offer.

export const RANGES = [
  { value: "hour", label: "Last hour" },
  { value: "day", label: "Last 24 hours" },
  { value: "week", label: "Last 7 days" },
  { value: "month", label: "Last 30 days" },
  { value: "custom", label: "Custom" },
] as const;

export type Range = (typeof RANGES)[number]["value"];

/** In seconds. */
export const LAST: Record<Exclude<Range, "custom">, number> = {
  hour: 3600,
  day: 86_400,
  week: 7 * 86_400,
  month: 30 * 86_400,
};

/** What the address says of a range. */
export interface RangeSearch {
  /** A usual one if not given. */
  range?: Range;
  /** With the custom range: local times such as `2026-03-01T02:00`. */
  from?: string;
  to?: string;
}

/** A local date and time from the address, as the server takes it. */
function instant(local: string | undefined): string | undefined {
  if (local === undefined) return undefined;
  const at = new Date(local);
  return Number.isNaN(at.getTime()) ? undefined : at.toISOString();
}

/** Two times, or the last so many seconds, counted back when it is asked for. */
export function between(
  s: RangeSearch,
  usual: Range,
): { from?: string; to?: string; last?: number } {
  const range = s.range ?? usual;
  return range === "custom" ? { from: instant(s.from), to: instant(s.to) } : { last: LAST[range] };
}

export const textOf = (v: unknown) =>
  typeof v === "string" && v !== "" ? v : typeof v === "number" ? String(v) : undefined;

export function oneOf<T extends string>(v: unknown, of: readonly T[]): T | undefined {
  return of.find((known) => known === v);
}

/** Those of `of` that a list such as `a,b` names; none for none. */
export function someOf<T extends string>(v: unknown, of: readonly T[]): T[] | undefined {
  const named = textOf(v)?.split(",") ?? [];
  const known = of.filter((o) => named.includes(o));
  return known.length === 0 ? undefined : known;
}

export function pageOf(v: unknown): number | undefined {
  const page = Number(v);
  return Number.isInteger(page) && page > 1 ? page : undefined;
}

export const rangeSearch = (s: Record<string, unknown>): RangeSearch => ({
  range: oneOf(
    s.range,
    RANGES.map((r) => r.value),
  ),
  from: textOf(s.from),
  to: textOf(s.to),
});
