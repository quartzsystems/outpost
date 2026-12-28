// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Choices for the company, user and group pickers.

import { displayName } from "../auth/displayName";
import type { User } from "../auth/session";
import type { Group } from "./groupsQueries";
import type { Company } from "./companiesQuery";

interface Option {
  value: string;
  label: string;
  disabled?: boolean;
}

/**
 * The companies you can access, plus any already chosen that you cannot
 * (shown, locked): saving keeps them instead of silently dropping them.
 */
export function companyOptions(
  companies: readonly Company[],
  chosen: readonly string[],
): Option[] {
  const known = new Set(companies.map((o) => o.id));
  return [
    ...companies.map((o) => ({ value: o.id, label: o.name })),
    ...chosen
      .filter((id) => !known.has(id))
      .map((id) => ({ value: id, label: "Company you cannot access", disabled: true })),
  ];
}

export function userOptions(users: readonly User[]): Option[] {
  return users.map((u) => ({ value: u.id, label: `${displayName(u)} (${u.email})` }));
}

export function groupOptions(groups: readonly Group[]): Option[] {
  return groups.map((g) => ({ value: g.id, label: g.name }));
}

/** "Acme, Globex +2", for table cells. */
export function namesSummary(names: readonly string[], shown = 2): string {
  const head = names.slice(0, shown).join(", ");
  return names.length > shown ? `${head} +${String(names.length - shown)}` : head;
}
