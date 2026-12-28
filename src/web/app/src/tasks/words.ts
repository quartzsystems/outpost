// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { TaskKind, TaskSystem, TaskView } from "./queries";
import { branches, type Condition, type Row, type Shell, type Test } from "./rows";

export const KIND: Record<TaskKind, string> = {
  bash: "Bash",
  batch: "Batch",
  powershell: "PowerShell",
  editor: "Script Editor",
};

/** In the order the Add menu lists them. */
export const KINDS = ["bash", "batch", "powershell", "editor"] as const satisfies readonly TaskKind[];

export const SYSTEM: Record<TaskSystem, string> = {
  windows: "Windows",
  macos: "macOS",
  linux: "Linux",
};

/** The systems a kind of task can be for. */
export const SYSTEMS_OF: Record<TaskKind, readonly TaskSystem[]> = {
  bash: ["macos", "linux"],
  batch: ["windows"],
  powershell: ["windows"],
  editor: ["windows", "macos", "linux"],
};

export const systemsText = (systems: readonly TaskSystem[]) =>
  (["windows", "macos", "linux"] as const)
    .filter((s) => systems.includes(s))
    .map((s) => SYSTEM[s])
    .join(", ");

export const SHELL: Record<Shell, string> = {
  bash: "Run Bash",
  batch: "Run Batch",
  powershell: "Run PowerShell",
};

export const COMPARISON: Record<Test["comparison"], string> = {
  equals: "equals",
  not_equals: "does not equal",
  contains: "contains",
  not_contains: "does not contain",
  greater: "is greater than",
  less: "is less than",
  empty: "is empty",
  not_empty: "is not empty",
};

export const comparesWithValue = (c: Test["comparison"]) => c !== "empty" && c !== "not_empty";

const testText = (t: Test) =>
  `@${t.variable}@ ${COMPARISON[t.comparison]}${
    comparesWithValue(t.comparison) ? ` ${t.value === "" ? "nothing" : t.value}` : ""
  }`;

export const conditionText = (c: Condition) =>
  c.tests.map(testText).join(c.join === "all" ? " and " : " or ");

const plural = (n: number, one: string) => `${String(n)} ${one}${n === 1 ? "" : "s"}`;

/** "1 hour 30 minutes", from seconds. */
export function durationText(seconds: number): string {
  const units: [number, string][] = [
    [86_400, "day"],
    [3600, "hour"],
    [60, "minute"],
    [1, "second"],
  ];
  let left = Math.round(seconds);
  const parts: string[] = [];
  for (const [size, name] of units) {
    const n = Math.floor(left / size);
    left -= n * size;
    if (n > 0) parts.push(plural(n, name));
  }
  return parts.length === 0 ? "0 seconds" : parts.slice(0, 2).join(" ");
}

/** The first line of a script that is not blank. */
function firstLine(script: string): string {
  const line = script.split("\n").find((l) => l.trim() !== "")?.trim() ?? "";
  return line.length > 80 ? `${line.slice(0, 80)}…` : line;
}

/** What a row does, in words. Variables are written `@name@`. */
export function rowText(row: Row): string {
  const { step } = row;
  switch (step.kind) {
    case "run": {
      const line = firstLine(step.script);
      return line === "" ? SHELL[step.shell] : `${SHELL[step.shell]}: ${line}`;
    }
    case "set_variable":
      return `Set @${step.variable}@ to ${step.value === "" ? "nothing" : step.value}`;
    case "log":
      return `Log: ${step.text}`;
    case "wait":
      return `Wait ${durationText(step.seconds)}`;
    case "end_task":
      return `End the task as ${step.succeeded ? "succeeded" : "failed"}${
        step.message === "" ? "" : `: ${step.message}`
      }`;
    case "if":
      return `If ${conditionText(step.condition)}`;
    case "loop":
      return step.repeat.kind === "times"
        ? `Repeat ${plural(step.repeat.times, "time")}`
        : `Repeat while ${conditionText(step.repeat.condition)}`;
  }
}

/** What a row is called: its own name, or what it does. */
export const rowTitle = (row: Row) => (row.name === "" ? rowText(row) : row.name);

/** Everything about a version as lines of text, to read and to compare. */
export function taskText(task: TaskView): string {
  const { content } = task;
  const lines = [
    `Name: ${task.name}`,
    ...(task.description === "" ? [] : [`Description: ${task.description}`]),
    `Systems: ${systemsText(task.systems)}`,
    `Timeout: ${durationText(task.timeout_seconds)}`,
    "",
  ];
  if (content.kind !== "editor") return [...lines, content.script].join("\n");
  const { parameters, rows } = content.document;
  if (parameters.length > 0) {
    lines.push("Parameters:");
    for (const p of parameters) {
      const about = [
        { text: "text", number: "number", yes_no: "yes/no" }[p.kind],
        ...(p.label === "" ? [] : [`"${p.label}"`]),
        ...(p.required ? ["required"] : []),
        ...(p.secret ? ["secret"] : []),
        ...(p.default === null ? [] : [`default ${p.default.value}`]),
      ];
      lines.push(`  ${p.name}: ${about.join(", ")}`);
    }
    lines.push("");
  }
  const write = (row: Row, indent: string) => {
    const { step } = row;
    const notes = [
      ...(row.enabled ? [] : ["off"]),
      ...(row.on_failure === "continue" ? ["continues on failure"] : []),
    ];
    if (step.kind === "run") {
      if (step.timeout !== null) notes.push(`timeout ${durationText(step.timeout)}`);
      if (step.retries > 0) notes.push(plural(step.retries, "retry").replace("retrys", "retries"));
      if (step.save_output_to !== null) notes.push(`output to @${step.save_output_to}@`);
    }
    const text = step.kind === "run" ? SHELL[step.shell] : rowText(row);
    lines.push(
      `${indent}${row.name === "" ? "" : `${row.name}: `}${text}${
        notes.length === 0 ? "" : ` (${notes.join(", ")})`
      }`,
    );
    if (step.kind === "run") {
      for (const line of step.script.split("\n")) lines.push(`${indent}  | ${line}`);
    }
    for (const b of branches(row)) {
      if (b.place.branch === "otherwise") lines.push(`${indent}Else`);
      for (const inner of b.rows) write(inner, `${indent}  `);
    }
  };
  for (const row of rows) write(row, "");
  return lines.join("\n");
}
