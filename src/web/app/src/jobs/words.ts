// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { durationText } from "../tasks/words";
import type { JobView, ParameterView, RunStatus, TargetSummary } from "./queries";

export const STATUS: Record<RunStatus, string> = {
  queued: "Queued",
  sent: "Sent",
  running: "Running",
  succeeded: "Succeeded",
  failed: "Failed",
  timed_out: "Timed out",
  cancelled: "Cancelled",
  expired: "Expired",
  skipped: "Skipped",
};

export const STATUS_COLOR: Record<RunStatus, string> = {
  queued: "gray",
  sent: "gray",
  running: "blue",
  succeeded: "teal",
  failed: "red",
  timed_out: "red",
  cancelled: "orange",
  expired: "yellow",
  skipped: "gray",
};

export const STATUSES = Object.keys(STATUS) as RunStatus[];

const COUNT = new Intl.NumberFormat();
export const devicesText = (n: number) => `${COUNT.format(n)} device${n === 1 ? "" : "s"}`;

const SOME = { site: "A site", company: "A company", group: "A group" };

/** "14 devices", a site, a company, a group, "All devices". */
export function targetText(job: Pick<JobView, "target" | "target_name">, devices: number): string {
  if (job.target === "all") return "All devices";
  if (job.target === "devices") return devicesText(devices);
  return job.target_name ?? SOME[job.target];
}

export const parameterText = (p: ParameterView) =>
  `${p.label === undefined || p.label === "" ? p.name : p.label}: ${p.secret ? "••••••" : (p.value ?? "")}`;

export const parametersText = (all: readonly ParameterView[]) => all.map(parameterText).join(", ");

/** How long something took, or has taken so far: "4 s", "2 min 5 s", "1 h 3 min". */
export function tookText(from: string | null, to: string | null, now = Date.now()): string | null {
  if (from === null) return null;
  const ms = Math.max(0, (to === null ? now : Date.parse(to)) - Date.parse(from));
  if (ms < 1000) return `${(ms / 1000).toFixed(1)} s`;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${String(s)} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return s % 60 === 0 ? `${String(m)} min` : `${String(m)} min ${String(s % 60)} s`;
  const h = Math.floor(m / 60);
  return m % 60 === 0 ? `${String(h)} h` : `${String(h)} h ${String(m % 60)} min`;
}

export const WAITS: readonly { value: string; label: string }[] = [
  { value: "online", label: "Only if online now" },
  { value: "3600", label: "1 hour" },
  { value: "14400", label: "4 hours" },
  { value: "86400", label: "24 hours" },
  { value: "259200", label: "3 days" },
  { value: "604800", label: "7 days" },
  { value: "2592000", label: "30 days" },
];

export const waitText = (seconds: number | null) =>
  seconds === null
    ? "Only devices that are online"
    : `Up to ${WAITS.find((w) => w.value === String(seconds))?.label ?? durationText(seconds)}`;

/** "Runs on 14 devices. 3 are offline and will run when they return. …" */
export function summaryText(s: TargetSummary, waits: boolean, systems: string): string {
  const are = (n: number) => `${COUNT.format(n)} ${n === 1 ? "is" : "are"}`;
  const parts = [`Runs on ${devicesText(waits ? s.runs : s.runs - s.offline)}.`];
  if (s.offline > 0) {
    parts.push(
      waits
        ? `${are(s.offline)} offline and will run when ${s.offline === 1 ? "it returns" : "they return"}.`
        : `${are(s.offline)} offline and will not run.`,
    );
  }
  if (s.other_system > 0) parts.push(`${are(s.other_system)} skipped: not ${systems}.`);
  if (s.scripts_off > 0) {
    parts.push(
      `${are(s.scripts_off)} skipped: ${s.scripts_off === 1 ? "its policy has" : "their policies have"} Scripts off.`,
    );
  }
  return parts.join(" ");
}
