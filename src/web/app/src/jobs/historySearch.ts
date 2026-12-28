// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What the address of Task History says. Apart from the page, which the
// route loads only when it is shown.

import type { TaskKind } from "../tasks/queries";
import { KINDS } from "../tasks/words";
import type { JobResult } from "./queries";

export const RANGES = [
  { value: "hour", label: "Last hour" },
  { value: "day", label: "Last 24 hours" },
  { value: "week", label: "Last 7 days" },
  { value: "month", label: "Last 30 days" },
  { value: "custom", label: "Custom" },
] as const;

type Range = (typeof RANGES)[number]["value"];

/** In seconds. */
export const LAST: Record<Exclude<Range, "custom">, number> = {
  hour: 3600,
  day: 86_400,
  week: 7 * 86_400,
  month: 30 * 86_400,
};

export interface HistorySearch {
  q?: string;
  /** The last 24 hours if not given. */
  range?: Range;
  /** With the custom range: local times such as `2026-03-01T02:00`. */
  from?: string;
  to?: string;
  task?: string;
  by?: string;
  start?: "manual" | "scheduled";
  company?: string;
  site?: string;
  result?: JobResult;
  kind?: TaskKind;
  page?: number;
}

const text = (v: unknown) =>
  typeof v === "string" && v !== "" ? v : typeof v === "number" ? String(v) : undefined;

function one<T extends string>(v: unknown, of: readonly T[]): T | undefined {
  return of.find((known) => known === v);
}

export function historySearch(s: Record<string, unknown>): HistorySearch {
  const page = Number(s.page);
  return {
    q: text(s.q),
    range: one(
      s.range,
      RANGES.map((r) => r.value),
    ),
    from: text(s.from),
    to: text(s.to),
    task: text(s.task),
    by: text(s.by),
    start: one(s.start, ["manual", "scheduled"]),
    company: text(s.company),
    site: text(s.site),
    result: one(s.result, ["any_failed", "all_succeeded", "unfinished"]),
    kind: one(s.kind, KINDS),
    page: Number.isInteger(page) && page > 1 ? page : undefined,
  };
}
