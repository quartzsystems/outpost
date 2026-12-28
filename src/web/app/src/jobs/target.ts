// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { Target } from "./queries";

/** What the target fields hold: every choice, whichever is chosen. */
export interface TargetValue {
  kind: Target["kind"];
  devices: readonly string[];
  company: string | null;
  site: string | null;
  group: string | null;
}

export const NO_TARGET: TargetValue = {
  kind: "devices",
  devices: [],
  company: null,
  site: null,
  group: null,
};

export function targetValue(target: Target): TargetValue {
  switch (target.kind) {
    case "devices":
      return { ...NO_TARGET, devices: target.device_ids };
    case "site":
      return { ...NO_TARGET, kind: "site", site: target.site_id };
    case "company":
      return { ...NO_TARGET, kind: "company", company: target.company_id };
    case "group":
      return { ...NO_TARGET, kind: "group", group: target.group_id };
    case "all":
      return { ...NO_TARGET, kind: "all" };
  }
}

/** The target, or null while something is still to be chosen. */
export function targetOf(value: TargetValue): Target | null {
  switch (value.kind) {
    case "devices":
      return value.devices.length === 0
        ? null
        : { kind: "devices", device_ids: [...value.devices] };
    case "site":
      return value.site === null ? null : { kind: "site", site_id: value.site };
    case "company":
      return value.company === null ? null : { kind: "company", company_id: value.company };
    case "group":
      return value.group === null ? null : { kind: "group", group_id: value.group };
    case "all":
      return { kind: "all" };
  }
}
