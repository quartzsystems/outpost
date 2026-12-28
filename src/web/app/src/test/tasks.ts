// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Tasks, jobs and runs, for tests.

import type { Schemas } from "../api/client";
import { ADA } from "./render";
import { ACME, OFFICE } from "./devices";

type TaskView = Schemas["TaskView"];
type JobView = Schemas["JobView"];
type RunView = Schemas["RunView"];
type Row = Schemas["TaskRow"];

const id = (kind: string, n: number) => `0192f0c4-0000-7000-8000-00000000${kind}${String(n).padStart(2, "0")}`;

export const row = (rowId: string, step: Schemas["TaskStep"], over: Partial<Row> = {}): Row => ({
  id: rowId,
  name: "",
  enabled: true,
  on_failure: "fail",
  step,
  ...over,
});

export const log = (rowId: string, text: string) => row(rowId, { kind: "log", text });

export function task(n: number, name: string, over: Partial<TaskView> = {}): TaskView {
  return {
    id: id("a1", n),
    version_id: id("a2", n),
    short_id: 400000000 + n,
    name,
    description: "",
    systems: ["macos", "linux"],
    timeout_seconds: 600,
    version: 1,
    content: { kind: "bash", script: "echo hello" },
    saved_by: "Ada Lovelace",
    saved_at: "2026-03-01T00:00:00Z",
    restored_from: null,
    ...over,
  };
}

export const item = (t: TaskView, over: Partial<Schemas["TaskItem"]> = {}): Schemas["TaskItem"] => ({
  id: t.id,
  short_id: t.short_id,
  name: t.name,
  description: t.description,
  kind: t.content.kind,
  systems: t.systems,
  timeout_seconds: t.timeout_seconds,
  version: t.version,
  saved_by: t.saved_by,
  saved_at: t.saved_at,
  last_run_at: null,
  scheduled: 0,
  ...over,
});

const NONE: Schemas["RunCountsView"] = {
  queued: 0,
  sent: 0,
  running: 0,
  succeeded: 0,
  failed: 0,
  timed_out: 0,
  cancelled: 0,
  expired: 0,
  skipped: 0,
};

export const counts = (over: Partial<Schemas["RunCountsView"]>) => ({ ...NONE, ...over });

export function job(n: number, t: TaskView, over: Partial<JobView> = {}): JobView {
  return {
    id: id("b1", n),
    short_id: 500000000 + n,
    task_id: t.id,
    task_short_id: t.short_id,
    task_name: t.name,
    task_deleted: false,
    kind: t.content.kind,
    version: t.version,
    target: "devices",
    target_name: null,
    parameters: [],
    started_by: { id: ADA.id, name: "Ada Lovelace" },
    schedule: null,
    counts: counts({ succeeded: 1 }),
    created_at: "2026-03-04T05:06:00Z",
    expires_at: "2026-03-05T05:06:00Z",
    finished_at: "2026-03-04T05:06:04Z",
    ...over,
  };
}

export function run(n: number, j: JobView, device: Schemas["DeviceView"], over: Partial<RunView> = {}): RunView {
  return {
    id: id("c1", n),
    job_id: j.id,
    job_short_id: j.short_id,
    task_id: j.task_id,
    task_short_id: j.task_short_id,
    task_name: j.task_name,
    kind: j.kind,
    started_by: "Ada Lovelace",
    scheduled: false,
    device_id: device.id,
    device_short_id: device.short_id,
    device_name: device.name,
    company_id: ACME.id,
    company_name: ACME.name,
    site_name: OFFICE.name,
    status: "succeeded",
    exit_code: 0,
    reason: "",
    cancel_requested: false,
    rows: [],
    output_bytes: 0,
    output_removed: false,
    created_at: j.created_at,
    sent_at: j.created_at,
    started_at: j.created_at,
    finished_at: j.finished_at,
    ...over,
  };
}
