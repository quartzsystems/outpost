// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { DeviceGroup, GroupScope } from "./queries";

export const GROUP_KIND: Record<DeviceGroup["kind"], string> = {
  static: "Static",
  dynamic: "Dynamic",
};

export const GROUP_SCOPE: Record<GroupScope["kind"], string> = {
  all: "All companies",
  company: "A company",
  site: "A site",
};

/** "All companies", "Acme Corp", "Acme Corp, Office". */
export function scopeText(g: Pick<DeviceGroup, "scope" | "company_name" | "site_name">): string {
  if (g.scope.kind === "all") return GROUP_SCOPE.all;
  const company = g.company_name ?? "A company";
  return g.site_name === null ? company : `${company}, ${g.site_name}`;
}
