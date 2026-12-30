// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { DeviceSearchField } from "./search";

/** What the address of a list of devices says: which of them it shows. */
export interface DeviceSearch {
  /** "general", "patching" or the id of a view of one's own. */
  view?: string;
  /** Only devices in this group, by its id. */
  group?: string;
  /** Words that any of the searched fields has. */
  q?: string;
  /** Only devices with the text of `found` in this field. */
  in?: DeviceSearchField;
  found?: string;
  /** A company's and a site's id. */
  company?: string;
  site?: string;
  user?: string;
  os?: string;
  model?: string;
}

const FIELDS: readonly DeviceSearchField[] = [
  "company",
  "site",
  "last_user",
  "device",
  "serial_number",
  "address",
  "os",
  "model",
];

export function deviceSearch(s: Record<string, unknown>): DeviceSearch {
  // The router reads "123" in an address as a number.
  const text = (key: string) => {
    const value = s[key];
    if (typeof value === "number") return String(value);
    return typeof value === "string" && value !== "" ? value : undefined;
  };
  const field = FIELDS.find((f) => f === s.in);
  const found = text("found");
  return {
    view: text("view"),
    group: text("group"),
    q: text("q"),
    in: found === undefined ? undefined : field,
    found: field === undefined ? undefined : found,
    company: text("company"),
    site: text("site"),
    user: text("user"),
    os: text("os"),
    model: text("model"),
  };
}
