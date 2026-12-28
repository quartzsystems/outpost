// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The rules of a dynamic group as the editor holds them: each condition as
// texts, which may still be incomplete.

import type { GroupCondition, GroupRules } from "./queries";

export type Field = GroupCondition["field"];

/** What is asked for a condition beside its operator. */
export type ValueKind =
  | "text"
  | "version"
  | "number"
  | "none"
  | "software"
  | "company"
  | "site"
  | "system"
  | "device_type"
  | "policy"
  | "package"
  | "group";

interface FieldInfo {
  label: string;
  ops: readonly { value: string; label: string }[];
  value: ValueKind;
  /** After a number. */
  unit?: string;
  max?: number;
}

const IS = { value: "is", label: "is" };
const IS_NOT = { value: "is_not", label: "is not" };
const CONTAINS = { value: "contains", label: "contains" };
const TEXT = [
  IS,
  IS_NOT,
  CONTAINS,
  { value: "does_not_contain", label: "does not contain" },
  { value: "starts_with", label: "starts with" },
  { value: "ends_with", label: "ends with" },
];
const VERSION_TEXT = [
  IS,
  CONTAINS,
  { value: "at_least", label: "version is at least" },
  { value: "below", label: "version is below" },
];
const AMOUNT = [
  { value: "at_least", label: "at least" },
  { value: "below", label: "below" },
];
const YES_NO = [
  { value: "yes", label: "yes" },
  { value: "no", label: "no" },
];

/** Every field, in the order they are offered. */
export const FIELDS: Record<Field, FieldInfo> = {
  company: { label: "Company", ops: [IS, IS_NOT], value: "company" },
  site: { label: "Site", ops: [IS, IS_NOT], value: "site" },
  name: { label: "Name", ops: TEXT, value: "text" },
  friendly_name: { label: "Friendly name", ops: TEXT, value: "text" },
  last_user: { label: "Last user", ops: TEXT, value: "text" },
  operating_system: { label: "Operating system", ops: [IS, IS_NOT], value: "system" },
  os_name: { label: "OS name", ops: VERSION_TEXT, value: "text" },
  os_version: { label: "OS version", ops: VERSION_TEXT, value: "text" },
  device_type: { label: "Device type", ops: [IS], value: "device_type" },
  virtual: { label: "Virtual", ops: YES_NO, value: "none" },
  architecture: { label: "Architecture", ops: [IS], value: "text" },
  manufacturer: { label: "Manufacturer", ops: [IS, CONTAINS], value: "text" },
  model: { label: "Model", ops: [IS, CONTAINS], value: "text" },
  memory: { label: "Memory installed", ops: AMOUNT, value: "number", unit: "GB", max: 1048576 },
  software: {
    label: "Software installed",
    ops: [
      { value: "has", label: "has" },
      { value: "does_not_have", label: "does not have" },
    ],
    value: "software",
  },
  agent_version: {
    label: "Agent version",
    ops: [IS, { value: "below", label: "is below" }],
    value: "version",
  },
  restart_pending: { label: "Restart pending", ops: YES_NO, value: "none" },
  last_seen: {
    label: "Last seen",
    ops: [
      { value: "within", label: "within" },
      { value: "not_within", label: "not within" },
    ],
    value: "number",
    unit: "days",
    max: 3650,
  },
  update_compliance: {
    label: "Update compliance",
    ops: AMOUNT,
    value: "number",
    unit: "%",
    max: 100,
  },
  update_policy: { label: "Update policy", ops: [IS, IS_NOT], value: "policy" },
  package: { label: "Package", ops: [IS, IS_NOT], value: "package" },
  group: { label: "Member of group", ops: [IS, IS_NOT], value: "group" },
};

export interface Draft {
  key: number;
  field: Field;
  op: string;
  /** What is typed or chosen; for software its name. */
  value: string;
  nameOp: "is" | "contains";
  versionOp: "any" | "is" | "at_least" | "below";
  version: string;
}

export interface DraftGroup {
  key: number;
  match: "all" | "any";
  conditions: readonly Draft[];
}

export interface DraftRules {
  match: "all" | "any";
  conditions: readonly Draft[];
  groups: readonly DraftGroup[];
}

let keys = 0;
const nextKey = () => (keys += 1);

/** An empty condition about `field`. */
export function newDraft(field: Field = "name"): Draft {
  return {
    key: nextKey(),
    field,
    op: field === "name" ? "contains" : (FIELDS[field].ops[0]?.value ?? "is"),
    value: "",
    nameOp: "contains",
    versionOp: "any",
    version: "",
  };
}

export const newDraftGroup = (): DraftGroup => ({
  key: nextKey(),
  match: "any",
  conditions: [newDraft(), newDraft()],
});

export const newRules = (): DraftRules => ({
  match: "all",
  conditions: [newDraft()],
  groups: [],
});

function draftOf(c: GroupCondition): Draft {
  const draft = newDraft(c.field);
  switch (c.field) {
    case "virtual":
    case "restart_pending":
      return { ...draft, op: c.value ? "yes" : "no" };
    case "device_type":
    case "architecture":
      return { ...draft, value: c.value };
    case "software":
      return {
        ...draft,
        op: c.op,
        value: c.name,
        nameOp: c.name_op,
        versionOp: c.version?.op ?? "any",
        version: c.version?.value ?? "",
      };
    case "last_seen":
      return { ...draft, op: c.op, value: String(c.days) };
    case "company":
    case "site":
    case "update_policy":
    case "package":
    case "group":
      return { ...draft, op: c.op, value: c.id };
    default:
      return { ...draft, op: c.op, value: String(c.value) };
  }
}

export const draftRules = (rules: GroupRules): DraftRules => ({
  match: rules.match,
  conditions: rules.conditions.map(draftOf),
  groups: rules.groups.map((g) => ({
    key: nextKey(),
    match: g.match,
    conditions: g.conditions.map(draftOf),
  })),
});

/** The condition, or null while something in it is missing. */
export function conditionOf(d: Draft): GroupCondition | null {
  const info = FIELDS[d.field];
  const value = d.value.trim();
  if (info.value !== "none" && value === "") return null;
  const compared = d.op === "at_least" || d.op === "below";
  if ((info.value === "version" || (info.value === "text" && compared)) && !/\d/.test(value)) {
    return null;
  }
  let what: Record<string, unknown>;
  switch (info.value) {
    case "none":
      what = { value: d.op === "yes" };
      break;
    case "number": {
      const n = Number(value);
      if (!Number.isInteger(n) || n < 1 || n > (info.max ?? n)) return null;
      what = d.field === "last_seen" ? { op: d.op, days: n } : { op: d.op, value: n };
      break;
    }
    case "software": {
      const versioned = d.op === "has" && d.versionOp !== "any";
      if (versioned && !/\d/.test(d.version)) return null;
      what = {
        op: d.op,
        name_op: d.nameOp,
        name: value,
        version: versioned ? { op: d.versionOp, value: d.version.trim() } : null,
      };
      break;
    }
    case "company":
    case "site":
    case "policy":
    case "package":
    case "group":
      what = { op: d.op, id: value };
      break;
    case "text":
    case "version":
    case "system":
    case "device_type":
      what = info.ops.length === 1 ? { value } : { op: d.op, value };
      break;
  }
  return { field: d.field, ...what } as GroupCondition;
}

/** The rules, or null while a condition is incomplete or there is none. */
export function rulesOf(draft: DraftRules): GroupRules | null {
  const whole = (drafts: readonly Draft[]): GroupCondition[] | null => {
    const all = drafts.map(conditionOf);
    return all.some((c) => c === null) ? null : (all as GroupCondition[]);
  };
  const conditions = whole(draft.conditions);
  if (conditions === null) return null;
  const groups: GroupRules["groups"] = [];
  for (const g of draft.groups) {
    const inside = whole(g.conditions);
    if (inside === null || inside.length === 0) return null;
    groups.push({ match: g.match, conditions: inside });
  }
  if (conditions.length === 0 && groups.length === 0) return null;
  return { format: 1, match: draft.match, conditions, groups };
}
