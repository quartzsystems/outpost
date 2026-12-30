// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The conditions of a view as its form holds them: texts that may still be
// incomplete.

import { COLUMNS, type DeviceColumn } from "./columns";
import type { ViewCondition, ViewOperator } from "./views";

/** What is asked for beside the operator. */
export type ValueKind = "none" | "text" | "number" | "whole" | "date" | "choices";

export const OPERATORS: Record<ViewOperator, { label: string; value: ValueKind }> = {
  is: { label: "is", value: "text" },
  is_not: { label: "is not", value: "text" },
  contains: { label: "contains", value: "text" },
  does_not_contain: { label: "does not contain", value: "text" },
  starts_with: { label: "starts with", value: "text" },
  is_empty: { label: "is empty", value: "none" },
  is_not_empty: { label: "is not empty", value: "none" },
  equal: { label: "=", value: "number" },
  not_equal: { label: "≠", value: "number" },
  less: { label: "<", value: "number" },
  greater: { label: ">", value: "number" },
  before: { label: "before", value: "date" },
  after: { label: "after", value: "date" },
  last_hours: { label: "in the last hours", value: "whole" },
  last_days: { label: "in the last days", value: "whole" },
  never: { label: "never", value: "none" },
  any_of: { label: "is any of", value: "choices" },
  none_of: { label: "is none of", value: "choices" },
  yes: { label: "yes", value: "none" },
  no: { label: "no", value: "none" },
};

const BY_KIND: Record<(typeof COLUMNS)[DeviceColumn]["kind"]["of"], ViewOperator[]> = {
  text: [
    "is",
    "is_not",
    "contains",
    "does_not_contain",
    "starts_with",
    "is_empty",
    "is_not_empty",
  ],
  number: ["equal", "not_equal", "less", "greater"],
  date: ["before", "after", "last_hours", "last_days", "never"],
  choice: ["any_of", "none_of"],
  yes_no: ["yes", "no"],
};

export const operatorsOf = (column: DeviceColumn) => BY_KIND[COLUMNS[column].kind.of];

/** A condition on this column that says nothing yet. */
export function newCondition(column: DeviceColumn): ViewCondition {
  const kind = COLUMNS[column].kind.of;
  // What people look for most.
  const operator = kind === "text" ? "contains" : kind === "date" ? "last_days" : operatorsOf(column)[0];
  return { column, operator: operator ?? "is", values: [] };
}

/** Whether its value is there. */
export function isComplete(c: ViewCondition): boolean {
  switch (OPERATORS[c.operator].value) {
    case "none":
      return true;
    case "choices":
      return c.values.length > 0;
    default:
      return (c.values[0] ?? "").trim() !== "";
  }
}

/** The start of a day ("2026-03-04") here, as the server takes it. */
export function dayStart(day: string): string {
  const [y = 0, m = 1, d = 1] = day.split("-").map(Number);
  const at = new Date(y, m - 1, d);
  return Number.isNaN(at.getTime()) || y < 1970 ? "" : at.toISOString();
}

/** And back again. */
export function dayOf(iso: string | undefined): string {
  if (iso === undefined || iso === "") return "";
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const two = (n: number) => String(n).padStart(2, "0");
  return `${String(at.getFullYear())}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}
