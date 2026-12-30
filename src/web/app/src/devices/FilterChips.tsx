// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Pill } from "@mantine/core";
import type { DeviceSearch } from "./deviceSearch";
import type { DeviceView } from "./queries";
import { FIELD_LABEL } from "./search";

/** The filters a search has set, each with a button that takes it off. */
export function FilterChips({
  search,
  names,
  devices,
  onRemove,
}: {
  search: DeviceSearch;
  /** Names of companies and sites that were chosen, by id. */
  names: ReadonlyMap<string, string>;
  /** Those the filters let through: they know the names, too. */
  devices: readonly DeviceView[];
  onRemove: (keys: (keyof DeviceSearch)[]) => void;
}) {
  const chips: { keys: (keyof DeviceSearch)[]; label: string }[] = [];
  const add = (key: keyof DeviceSearch, label: string, text: string | undefined) => {
    if (search[key] !== undefined) chips.push({ keys: [key], label: text === undefined ? label : `${label}: ${text}` });
  };
  add("q", "Search", search.q);
  if (search.in !== undefined) {
    chips.push({ keys: ["in", "found"], label: `${FIELD_LABEL[search.in]}: *${search.found ?? ""}*` });
  }
  add(
    "company",
    FIELD_LABEL.company,
    names.get(search.company ?? "") ?? devices.find((d) => d.company.id === search.company)?.company.name,
  );
  add(
    "site",
    FIELD_LABEL.site,
    names.get(search.site ?? "") ?? devices.find((d) => d.site.id === search.site)?.site.name,
  );
  add("user", FIELD_LABEL.last_user, search.user);
  add("os", FIELD_LABEL.os, search.os?.trim());
  add("model", FIELD_LABEL.model, search.model?.trim());
  if (chips.length === 0) return null;
  return (
    <Pill.Group role="group" aria-label="Filters set" gap="xs">
      {chips.map((c) => (
        <Pill
          key={c.keys[0]}
          size="md"
          withRemoveButton
          onRemove={() => {
            onRemove(c.keys);
          }}
          removeButtonProps={{ "aria-label": `Remove ${c.label}`, "aria-hidden": false, tabIndex: 0 }}
        >
          {c.label}
        </Pill>
      ))}
    </Pill.Group>
  );
}
