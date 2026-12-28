// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, resetApi, respond, respondWith, result } from "../test/apiMock";
import { ACME, OFFICE, site } from "../test/devices";
import { ADA, companyPage, renderApp, signIn } from "../test/render";
import { item, task } from "../test/tasks";
import type { SaveScheduledTask, ScheduledTask } from "./queries";

vi.mock("../api/client", () => import("../test/apiMock"));

const BACKUP = task(1, "Back up", {
  content: {
    kind: "editor",
    document: {
      format: 1,
      parameters: [
        { name: "token", label: "Token", kind: "text", default: null, required: true, secret: true },
      ],
      rows: [],
    },
  },
});

function entry(n: number, name: string, over: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: `0192f0c4-0000-7000-8000-0000000d00${String(n).padStart(2, "0")}`,
    short_id: 600000000 + n,
    name,
    task_id: BACKUP.id,
    task_short_id: BACKUP.short_id,
    task_name: BACKUP.name,
    version: null,
    parameters: [{ name: "token", label: "Token", secret: true, value: null }],
    target: { kind: "company", company_id: ACME.id },
    target_name: ACME.name,
    schedule: { kind: "daily", time: "02:00" },
    time_zone: "America/New_York",
    wait_seconds: 86_400,
    paused: false,
    pause_reason: null,
    next_at: "2026-03-05T07:00:00Z",
    last_at: "2026-03-04T07:00:00Z",
    last_job: { id: "j", short_id: 500000001, finished: true, any_failed: true },
    finished_at: null,
    saved_by: { id: ADA.id, name: "Ada Lovelace" },
    created_at: "2026-03-01T00:00:00Z",
    updated_at: "2026-03-01T00:00:00Z",
    ...over,
  };
}

const NIGHTLY = entry(1, "Nightly");
const ONCE = entry(2, "Just once", {
  schedule: { kind: "once", at: "2026-03-01T02:00" },
  next_at: null,
  finished_at: "2026-03-01T07:00:00Z",
});

beforeEach(() => {
  resetApi();
  signIn(ADA);
  respond("GET", "/api/v1/rmm/scheduled-tasks", 200, { items: [NIGHTLY, ONCE] });
  respond("GET", "/api/v1/rmm/scheduled-tasks/{id}", 200, NIGHTLY);
  respond("GET", "/api/v1/rmm/scheduled-tasks/{id}/firings", 200, {
    items: [
      {
        id: "f",
        due_at: "2026-03-04T07:00:00Z",
        fired_at: "2026-03-04T07:00:01Z",
        reason: "the one before still runs",
        job: null,
      },
    ],
  });
  respond("GET", "/api/v1/rmm/tasks", 200, { items: [item(BACKUP)] });
  respond("GET", "/api/v1/rmm/tasks/{id}", 200, BACKUP);
  respond("GET", "/api/v1/rmm/tasks/{id}/versions", 200, { items: [] });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
  respond("POST", "/api/v1/rmm/jobs/preview", 200, {
    runs: 1,
    offline: 0,
    other_system: 0,
    scripts_off: 0,
  });
});

describe("Scheduled Tasks", () => {
  it("lists the active and the finished ones, and pauses one", async () => {
    const user = userEvent.setup();
    respond("POST", "/api/v1/rmm/scheduled-tasks/{id}/pause", 200, { ...NIGHTLY, paused: true });
    renderApp("/scheduled-tasks");
    let table = within(await screen.findByRole("table", { name: "Scheduled tasks" }));
    const cells = within(table.getAllByRole("row")[1] as HTMLElement)
      .getAllByRole("cell")
      .map((c) => c.textContent);
    expect(cells.slice(0, 4)).toEqual([
      "Nightly",
      "Back up",
      "Acme Corp",
      "Every day at 02:00 Eastern",
    ]);
    expect(cells[6]).toBe("Failed");
    await user.click(table.getByRole("switch", { name: "Nightly is active" }));
    expect(api.POST).toHaveBeenCalledWith("/api/v1/rmm/scheduled-tasks/{id}/pause", {
      params: { path: { id: NIGHTLY.id } },
    });

    await user.click(screen.getByRole("tab", { name: "Finished" }));
    table = within(await screen.findByRole("table", { name: "Scheduled tasks" }));
    expect(table.getByRole("link", { name: "Just once" })).toBeTruthy();
    expect(table.queryByRole("link", { name: "Nightly" })).toBeNull();
  });

  it("changes one without asking for its secrets again, and shows its history", async () => {
    const user = userEvent.setup();
    let sent: SaveScheduledTask | undefined;
    respondWith("PUT", "/api/v1/rmm/scheduled-tasks/{id}", (body) => {
      sent = body as SaveScheduledTask;
      return result(200, NIGHTLY);
    });
    renderApp(`/scheduled-tasks/${String(NIGHTLY.short_id)}`);
    expect(await screen.findByText("Skipped: the one before still runs")).toBeTruthy();
    expect((await screen.findByLabelText<HTMLInputElement>(/^Token/)).placeholder).toBe("Unchanged");
    await user.click(screen.getByRole("combobox", { name: "When" }));
    await user.click(await screen.findByRole("option", { name: "Every week" }));
    await user.click(screen.getByRole("checkbox", { name: "Friday" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(sent).toEqual({
        name: "Nightly",
        task_id: BACKUP.id,
        version: null,
        target: { kind: "company", company_id: ACME.id },
        parameters: [],
        schedule: { kind: "weekly", days: ["monday", "friday"], time: "02:00" },
        time_zone: "America/New_York",
        wait_seconds: 86_400,
      });
    });
  });

  it("makes one for all devices from the Run dialog", async () => {
    const user = userEvent.setup();
    let sent: SaveScheduledTask | undefined;
    respondWith("POST", "/api/v1/rmm/scheduled-tasks", (body) => {
      sent = body as SaveScheduledTask;
      return result(201, NIGHTLY);
    });
    const { router } = renderApp("/scheduled-tasks");
    await user.click(await screen.findByRole("button", { name: "Schedule Task" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Schedule Task" }));
    await user.click(dialog.getByRole("combobox", { name: "Task" }));
    await user.click(await screen.findByRole("option", { name: /^Back up/ }));
    await user.click(dialog.getByRole("radio", { name: "All Devices" }));
    await user.type(await dialog.findByLabelText(/^Token/), "x");
    await user.click(dialog.getByRole("combobox", { name: "When" }));
    await user.click(await screen.findByRole("option", { name: "Every so often" }));
    await user.click(dialog.getByRole("button", { name: "Schedule" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/scheduled-tasks/${String(NIGHTLY.short_id)}`);
    });
    expect(sent).toMatchObject({
      name: null,
      target: { kind: "all" },
      schedule: { kind: "every", every: 1, unit: "hours" },
    });
  });
});
