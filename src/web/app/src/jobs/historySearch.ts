// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What the address of Task History says. Apart from the page, which the
// route loads only when it is shown.

import { oneOf, pageOf, rangeSearch, textOf, type RangeSearch } from "../components/range";
import type { TaskKind } from "../tasks/queries";
import { KINDS } from "../tasks/words";
import type { JobResult } from "./queries";

/** The last 24 hours if there is no range. */
export interface HistorySearch extends RangeSearch {
  q?: string;
  task?: string;
  by?: string;
  start?: "manual" | "scheduled";
  company?: string;
  site?: string;
  result?: JobResult;
  kind?: TaskKind;
  page?: number;
}

export function historySearch(s: Record<string, unknown>): HistorySearch {
  return {
    q: textOf(s.q),
    ...rangeSearch(s),
    task: textOf(s.task),
    by: textOf(s.by),
    start: oneOf(s.start, ["manual", "scheduled"]),
    company: textOf(s.company),
    site: textOf(s.site),
    result: oneOf(s.result, ["any_failed", "all_succeeded", "unfinished"]),
    kind: oneOf(s.kind, KINDS),
    page: pageOf(s.page),
  };
}
