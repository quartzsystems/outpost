// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Updates in words.

import { devicesText } from "../jobs/words";
import type {
  DeviceUpdate,
  PatchAction,
  PatchJobSummary,
  PatchOrder,
  UpdateStatus,
  UpdateSummary,
} from "./queries";

export const STATUS: Record<UpdateStatus, string> = {
  installed: "Installed",
  pending: "Pending",
  missing: "Missing",
  not_deployed: "Not Deployed",
  excluded: "Excluded",
};

export const STATUSES = Object.keys(STATUS) as UpdateStatus[];

/** Of a badge and, for the three that count, of the chart. */
export const STATUS_COLOR: Record<UpdateStatus, string> = {
  installed: "green",
  pending: "yellow",
  missing: "red",
  not_deployed: "gray",
  excluded: "gray",
};

/** As Microsoft rates them. */
export const SEVERITIES = ["Critical", "Important", "Moderate", "Low"] as const;

export const kbText = (kb: number | null) => (kb === null ? null : `KB${String(kb)}`);

/** "Policy", or "Manual (Ada Lovelace)". */
export function installedByText(u: Pick<DeviceUpdate, "installed_by" | "installer">) {
  if (u.installed_by === null) return null;
  if (u.installed_by === "policy") return "Policy";
  return u.installer === null ? "Manual" : `Manual (${u.installer})`;
}

/** The system's own code, as people look it up: "0x80240022". */
export function codeText(code: number | null): string | null {
  return code === null ? null : `0x${(code >>> 0).toString(16).toUpperCase().padStart(8, "0")}`;
}

export const updatesText = (n: number) => `${String(n)} update${n === 1 ? "" : "s"}`;

export const ACTION: Record<PatchAction, string> = {
  assess: "Run Assessment",
  install_all: "Install Updates Now",
  restart: "Restart",
};

/** "On 14 devices. 3 are offline and will do it when they return." */
export function summaryText(s: PatchJobSummary, waits: boolean): string {
  const now = waits ? s.runs : s.runs - s.offline;
  const parts = [`On ${devicesText(now)}.`];
  if (s.offline > 0) {
    const are = `${String(s.offline)} ${s.offline === 1 ? "is" : "are"} offline and`;
    parts.push(
      waits
        ? `${are} will do it when ${s.offline === 1 ? "it returns" : "they return"}.`
        : `${are} will be left out.`,
    );
  }
  return parts.join(" ");
}

export function orderText(o: PatchOrder): string {
  switch (o.kind) {
    case "assess":
      return "Run Assessment";
    case "install_all":
      return "Install Updates Now";
    case "install":
      return `Install ${updatesText(o.updates)}`;
    case "restart":
      return o.delay_seconds === 0
        ? "Restart"
        : `Restart after ${String(Math.round(o.delay_seconds / 60))} min`;
  }
}

/** "Installing 2 of 5: Cumulative Update …" */
export function progressText(p: NonNullable<UpdateSummary["progress"]>): string {
  const what = {
    assessing: "Looking for updates",
    downloading: "Downloading",
    installing: "Installing",
    restarting: "Restarting",
  }[p.kind];
  // What is under way is one more than what is done.
  const of =
    p.total === 0 ? "" : ` ${String(Math.min(p.done + 1, p.total))} of ${String(p.total)}`;
  return `${what}${of}${p.title === "" ? "" : `: ${p.title}`}`;
}
