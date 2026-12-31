// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The variables a Script Editor task's rows can use.

import type { TaskDocument } from "./queries";
import { each } from "./rows";

export interface Variable {
  name: string;
  about: string;
}

export interface Variables {
  parameters: Variable[];
  rows: Variable[];
  built_in: Variable[];
}

/** Set by Outpost, and read-only. As `core/task` has them. */
const BUILT_IN: Variable[] = [
  { name: "exit_code", about: "The last script's exit code" },
  { name: "output", about: "What the last script printed" },
  { name: "now", about: "The time now" },
  { name: "device_id", about: "The device's id" },
  { name: "device_name", about: "The device's name" },
  { name: "device_friendly_name", about: "Its friendly name" },
  { name: "device_os", about: "Its system: windows, macos or linux" },
  { name: "device_os_version", about: "The system's version" },
  { name: "device_architecture", about: "Its architecture" },
  { name: "device_type", about: "desktop or server, which a hypervisor is, too" },
  { name: "device_last_restart", about: "When it last restarted" },
  { name: "company", about: "Its company" },
  { name: "site", about: "Its site" },
];

export const NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const SET = /::outpost set ([A-Za-z_][A-Za-z0-9_]*)=/g;

/** Every variable of a task, from where each comes. */
export function variablesOf(document: TaskDocument): Variables {
  const set = new Map<string, Variable>();
  const add = (name: string | null, about: string) => {
    if (name !== null && NAME.test(name) && !set.has(name.toLowerCase())) {
      set.set(name.toLowerCase(), { name, about });
    }
  };
  each(document.rows, ({ step }) => {
    if (step.kind === "set_variable") add(step.variable, "Set by a row");
    if (step.kind === "run") {
      add(step.save_output_to, "A script's output");
      for (const [, name] of step.script.matchAll(SET)) add(name ?? null, "Set by a script");
    }
  });
  const parameters = document.parameters
    .filter((p) => NAME.test(p.name))
    .map((p) => ({ name: p.name, about: p.label === "" ? "Parameter" : p.label }));
  // Names are one regardless of case; parameters and built-in ones come first.
  const known = new Set([...parameters, ...BUILT_IN].map((v) => v.name.toLowerCase()));
  return {
    parameters,
    rows: [...set.entries()].filter(([key]) => !known.has(key)).map(([, v]) => v),
    built_in: BUILT_IN,
  };
}

/** For a Select or a menu: the variables under the headers they are shown with. */
export function variableGroups(v: Variables): { group: string; items: Variable[] }[] {
  return [
    { group: "Parameters", items: v.parameters },
    { group: "Set by Rows", items: v.rows },
    { group: "Built In", items: v.built_in },
  ].filter((g) => g.items.length > 0);
}
