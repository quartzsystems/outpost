// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The rows of a Script Editor task as a tree: finding, changing and moving
// them. Nothing here changes what it is given.

import type { Schemas } from "../api/client";
import { newId } from "../policies/words";

export type Row = Schemas["TaskRow"];
export type Step = Schemas["TaskStep"];
export type StepKind = Step["kind"];
export type Condition = Schemas["TaskCondition"];
export type Test = Schemas["TaskTest"];
export type Shell = Schemas["TaskShell"];

/** A list of rows: the task's own (`row` null), or one inside a logic row. */
export interface Place {
  row: string | null;
  branch: "rows" | "then" | "otherwise";
}

export const TOP: Place = { row: null, branch: "rows" };

export const samePlace = (a: Place, b: Place) => a.row === b.row && a.branch === b.branch;

/** The lists of rows inside a row, in the order shown. */
export function branches(row: Row): { place: Place; rows: Row[] }[] {
  const { step } = row;
  if (step.kind === "loop") return [{ place: { row: row.id, branch: "rows" }, rows: step.rows }];
  if (step.kind !== "if") return [];
  return [
    { place: { row: row.id, branch: "then" }, rows: step.then },
    ...(step.otherwise === null
      ? []
      : [{ place: { row: row.id, branch: "otherwise" as const }, rows: step.otherwise }]),
  ];
}

/** `row` with every list inside it changed by `f`. */
function within(row: Row, f: (rows: Row[], place: Place) => Row[]): Row {
  const { step } = row;
  if (step.kind === "loop") {
    return { ...row, step: { ...step, rows: f(step.rows, { row: row.id, branch: "rows" }) } };
  }
  if (step.kind === "if") {
    return {
      ...row,
      step: {
        ...step,
        then: f(step.then, { row: row.id, branch: "then" }),
        otherwise:
          step.otherwise === null
            ? null
            : f(step.otherwise, { row: row.id, branch: "otherwise" }),
      },
    };
  }
  return row;
}

/** Calls `f` for every row, from top to bottom, those inside others included. */
export function each(rows: readonly Row[], f: (row: Row, depth: number) => void, depth = 0): void {
  for (const row of rows) {
    f(row, depth);
    for (const b of branches(row)) each(b.rows, f, depth + 1);
  }
}

/** The number each row is shown with, by id: from top to bottom. */
export function numbers(rows: readonly Row[]): Map<string, number> {
  const out = new Map<string, number>();
  each(rows, (row) => out.set(row.id, out.size + 1));
  return out;
}

export function find(rows: readonly Row[], id: string): Row | null {
  let found: Row | null = null;
  each(rows, (row) => {
    if (row.id === id) found = row;
  });
  return found;
}

export function update(rows: readonly Row[], id: string, f: (row: Row) => Row): Row[] {
  return rows.map((row) => (row.id === id ? f(row) : within(row, (inner) => update(inner, id, f))));
}

export function remove(rows: readonly Row[], id: string): Row[] {
  return rows
    .filter((row) => row.id !== id)
    .map((row) => within(row, (inner) => remove(inner, id)));
}

/** Puts `row` into the list at `place`, before what is at `index` there. */
export function insert(
  rows: readonly Row[],
  place: Place,
  index: number,
  row: Row,
  here: Place = TOP,
): Row[] {
  if (samePlace(place, here)) return [...rows.slice(0, index), row, ...rows.slice(index)];
  return rows.map((r) => within(r, (inner, at) => insert(inner, place, index, row, at)));
}

/** Where a row is. */
export function locate(
  rows: readonly Row[],
  id: string,
  here: Place = TOP,
): { place: Place; index: number } | null {
  const index = rows.findIndex((r) => r.id === id);
  if (index !== -1) return { place: here, index };
  for (const row of rows) {
    for (const b of branches(row)) {
      const found = locate(b.rows, id, b.place);
      if (found !== null) return found;
    }
  }
  return null;
}

/** Whether `place` is inside the row `id`, at any depth. */
export function isInside(rows: readonly Row[], id: string, place: Place): boolean {
  if (place.row === null) return false;
  const row = find(rows, id);
  return row !== null && find([row], place.row) !== null;
}

/**
 * Moves a row to before what is at `index` in the list at `place`, as the
 * rows are now. Null if it would not move, or would end up inside itself.
 */
export function move(rows: readonly Row[], id: string, place: Place, index: number): Row[] | null {
  const from = locate(rows, id);
  const row = find(rows, id);
  if (from === null || row === null || isInside(rows, id, place)) return null;
  let to = index;
  if (samePlace(from.place, place)) {
    if (index === from.index || index === from.index + 1) return null;
    if (index > from.index) to -= 1;
  }
  return insert(remove(rows, id), place, to, row);
}

/** Every gap a row could be put into, from top to bottom. */
function gaps(rows: readonly Row[], here: Place = TOP): { place: Place; index: number }[] {
  return [
    ...rows.flatMap((row, index) => [
      { place: here, index },
      ...branches(row).flatMap((b) => gaps(b.rows, b.place)),
    ]),
    { place: here, index: rows.length },
  ];
}

/** Moves a row one gap up or down, into and out of logic rows on the way. */
export function nudge(rows: readonly Row[], id: string, by: -1 | 1): Row[] | null {
  const from = locate(rows, id);
  if (from === null) return null;
  const all = gaps(rows).filter((g) => !isInside(rows, id, g.place));
  const at = all.findIndex((g) => samePlace(g.place, from.place) && g.index === from.index);
  // The gap after it is where it is, too.
  const target = all[by === -1 ? at - 1 : at + 2];
  return target === undefined ? null : move(rows, id, target.place, target.index);
}

/** A copy, with ids of its own. */
export function copy(row: Row): Row {
  return { ...within(row, (inner) => inner.map(copy)), id: newId() };
}

/** Puts a copy of a row after it. */
export function duplicate(rows: readonly Row[], id: string): Row[] {
  const at = locate(rows, id);
  const row = find(rows, id);
  return at === null || row === null ? [...rows] : insert(rows, at.place, at.index + 1, copy(row));
}

const NEW_TEST: Test = { variable: "exit_code", comparison: "equals", value: "0" };

/** What the Add Row menu offers. */
export type NewRow =
  | "if"
  | "if_else"
  | "loop"
  | "run_powershell"
  | "run_batch"
  | "run_bash"
  | "set_variable"
  | "log"
  | "wait"
  | "end_task";

function newStep(kind: NewRow): Step {
  const condition: Condition = { join: "all", tests: [NEW_TEST] };
  const run = (shell: Shell): Step => ({
    kind: "run",
    shell,
    script: "",
    timeout: null,
    retries: 0,
    save_output_to: null,
  });
  switch (kind) {
    case "if":
      return { kind: "if", condition, then: [], otherwise: null };
    case "if_else":
      return { kind: "if", condition, then: [], otherwise: [] };
    case "loop":
      return { kind: "loop", repeat: { kind: "times", times: 3 }, rows: [] };
    case "run_powershell":
      return run("powershell");
    case "run_batch":
      return run("batch");
    case "run_bash":
      return run("bash");
    case "set_variable":
      return { kind: "set_variable", variable: "", value: "" };
    case "log":
      return { kind: "log", text: "" };
    case "wait":
      return { kind: "wait", seconds: 5 };
    case "end_task":
      return { kind: "end_task", succeeded: true, message: "" };
  }
}

export const newRow = (kind: NewRow): Row => ({
  id: newId(),
  name: "",
  enabled: true,
  on_failure: "fail",
  step: newStep(kind),
});
