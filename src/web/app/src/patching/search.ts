// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What the addresses of Updates and Update History say. Apart from the pages,
// which the routes load only when they are shown.

import {
  oneOf,
  pageOf,
  rangeSearch,
  someOf,
  textOf,
  type RangeSearch,
} from "../components/range";
import { CLASSIFICATIONS, type Classification } from "../policies/updateWords";
import type { UpdateSort, UpdateStatus } from "./queries";
import { SEVERITIES, STATUSES } from "./words";

const SORTS: readonly UpdateSort[] = [
  "since",
  "kb",
  "title",
  "device",
  "company",
  "site",
  "status",
  "classification",
  "severity",
  "installed_by",
];

type Severity = (typeof SEVERITIES)[number];

/** Lists are joined with commas, to be read in the address. */
interface Common {
  q?: string;
  company?: string;
  site?: string;
  classification?: string;
  severity?: string;
  page?: number;
}

export interface UpdateSearch extends Common {
  /** Pending and Missing if not given. */
  status?: string;
  type?: "desktop" | "server";
  /** One row for each update rather than for each device that has it. */
  grouped?: true;
  sort?: UpdateSort;
  order?: "asc" | "desc";
}

/** The last 30 days if there is no range. */
export interface UpdateHistorySearch extends Common, RangeSearch {
  result?: "succeeded" | "failed";
  by?: "policy" | "manual";
}

const VALUES = CLASSIFICATIONS.map((c) => c.value);

const joined = (list: readonly string[] | undefined) => list?.join(",");

const common = (s: Record<string, unknown>): Common => ({
  q: textOf(s.q),
  company: textOf(s.company),
  site: textOf(s.site),
  classification: joined(someOf(s.classification, VALUES)),
  severity: joined(someOf(s.severity, SEVERITIES)),
  page: pageOf(s.page),
});

export const updateSearch = (s: Record<string, unknown>): UpdateSearch => ({
  ...common(s),
  status: s.status === "all" ? "all" : joined(someOf(s.status, STATUSES)),
  type: oneOf(s.type, ["desktop", "server"]),
  grouped: s.grouped === true ? true : undefined,
  sort: oneOf(s.sort, SORTS),
  order: oneOf(s.order, ["asc", "desc"]),
});

export const updateHistorySearch = (s: Record<string, unknown>): UpdateHistorySearch => ({
  ...common(s),
  ...rangeSearch(s),
  result: oneOf(s.result, ["succeeded", "failed"]),
  by: oneOf(s.by, ["policy", "manual"]),
});

/** What the Status filter shows for the address. */
export function statusesOf(s: Pick<UpdateSearch, "status">): UpdateStatus[] {
  if (s.status === undefined) return ["pending", "missing"];
  return someOf(s.status, STATUSES) ?? [];
}

export const classificationsOf = (s: Common): Classification[] =>
  someOf(s.classification, VALUES) ?? [];

export const severitiesOf = (s: Common): Severity[] => someOf(s.severity, SEVERITIES) ?? [];

/** For the address: nothing for the usual choice, "all" for no filter. */
export function statusSearch(chosen: readonly UpdateStatus[]): string | undefined {
  if (chosen.length === 0) return "all";
  const usual = chosen.length === 2 && chosen.includes("pending") && chosen.includes("missing");
  return usual ? undefined : chosen.join(",");
}
