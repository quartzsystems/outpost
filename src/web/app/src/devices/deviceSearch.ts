// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/** What the address of a list of devices says. */
export interface DeviceSearch {
  /** Only devices in this group, by its id. */
  group?: string;
}

export function deviceSearch(s: Record<string, unknown>): DeviceSearch {
  return { group: typeof s.group === "string" && s.group !== "" ? s.group : undefined };
}
