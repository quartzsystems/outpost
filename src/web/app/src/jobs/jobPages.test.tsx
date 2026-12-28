// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { api, resetApi, respond, respondWith, result } from "../test/apiMock";
import { ACME, device, OFFICE, site } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, companyPage, GRACE, renderApp, signIn } from "../test/render";
import { counts, item, job, log, run, task } from "../test/tasks";
import type { JobView, RunView } from "./queries";

// Its charts and terminal take long to load on a busy machine; the tests wait
// for what the page does, not for that.
beforeAll(async () => {
  await import("../devices/DevicePage");
}, 60_000);

vi.mock("../api/client", () => import("../test/apiMock"));

const ONE = device(1, "ONE");
const TWO = device(2, "TWO");
const REPORT = task(3, "Report", {
  systems: ["windows"],
  content: {
    kind: "editor",
    document: {
      format: 1,
      parameters: [
        { name: "who", label: "Who", kind: "text", default: { source: "typed", value: "all" }, required: true, secret: false },
        { name: "token", label: "", kind: "text", default: null, required: true, secret: true },
      ],
      rows: [log("a", "Begin"), log("b", "Middle")],
    },
  },
});

beforeEach(() => {
  resetApi();
  signIn(ADA);
  respond("GET", "/api/v1/rmm/tasks", 200, { items: [item(REPORT)] });
  respond("GET", "/api/v1/rmm/tasks/{id}", 200, REPORT);
  respond("GET", "/api/v1/rmm/tasks/{id}/versions/{version}", 200, REPORT);
  respond("GET", "/api/v1/rmm/jobs/starters", 200, { items: [{ id: ADA.id, name: "Ada Lovelace" }] });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
  respond("GET", "/api/v1/rmm/devices", 200, { items: [ONE, TWO], total: 2, matching: 2 });
  respond("GET", "/api/v1/rmm/devices/{id}", 200, ONE);
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, { items: [] });
  respond("GET", "/api/v1/rmm/policies", 200, { items: [] });
  respond("POST", "/api/v1/rmm/runs/watch", 204);
});

const show = (j: JobView, runs: RunView[]) => {
  respond("GET", "/api/v1/rmm/jobs/{id}", 200, j);
  respond("GET", "/api/v1/rmm/jobs/{id}/runs", 200, { items: runs });
  respondWith("GET", "/api/v1/rmm/runs/{id}", (_body, request) =>
    result(200, runs.find((r) => r.id === request.params?.path?.id)),
  );
};

describe("Running a task", () => {
  it("on the selected devices: fills in the parameters, says where it runs, and leads to the job", async () => {
    const user = userEvent.setup();
    respond("POST", "/api/v1/rmm/jobs/preview", 200, {
      runs: 2,
      offline: 1,
      other_system: 0,
      scripts_off: 0,
    });
    const made = job(1, REPORT);
    show(made, []);
    let sent: unknown;
    respondWith("POST", "/api/v1/rmm/jobs", (body) => {
      sent = body;
      return result(201, made);
    });
    const { router } = renderApp("/devices");
    await user.click(await screen.findByRole("checkbox", { name: "Select all shown" }));
    await user.click(screen.getByRole("button", { name: "Run" }));
    await user.click(await screen.findByRole("menuitem", { name: "Task" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Run Task" }));
    await user.click(dialog.getByRole("combobox", { name: "Task" }));
    await user.click(await screen.findByRole("option", { name: "Report (Script Editor)" }));
    expect((await dialog.findByLabelText<HTMLInputElement>(/^Who/)).value).toBe("all");
    expect((await dialog.findByText(/^Runs on/)).textContent).toBe(
      "Runs on 2 devices. 1 is offline and will run when it returns.",
    );
    await user.click(dialog.getByRole("button", { name: "Run Now" }));
    expect((await dialog.findByRole("alert")).textContent).toBe("Fill in the parameters.");
    const secret = dialog.getByLabelText<HTMLInputElement>(/^token/);
    expect(secret.type).toBe("password");
    await user.type(secret, "s3cret");
    await user.click(dialog.getByRole("button", { name: "Run Now" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/task-history/${String(made.short_id)}`);
    });
    expect(sent).toEqual({
      task_id: REPORT.id,
      target: { kind: "devices", device_ids: [ONE.id, TWO.id] },
      parameters: [
        { name: "who", value: "all" },
        { name: "token", value: "s3cret" },
      ],
      wait_seconds: 86_400,
    });
  });

  it("is not offered without the permission", async () => {
    signIn(GRACE);
    renderApp("/devices");
    await screen.findByRole("table", { name: "Devices" });
    expect(screen.queryByRole("button", { name: "Run" })).toBeNull();
    // Nor is a terminal.
    await userEvent.click(screen.getByRole("button", { name: "Remote for ONE" }));
    expect(await screen.findByRole("menuitem", { name: "Remote Desktop" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Terminal" })).toBeNull();
  });
});

describe("Task History", () => {
  it("keeps the range and the filters in the address, and asks the server by them", async () => {
    const user = userEvent.setup();
    const jobs = [
      job(1, REPORT, {
        parameters: [
          { name: "who", label: "Who", secret: false, value: "all" },
          { name: "token", secret: true, value: null },
        ],
      }),
      job(2, REPORT, {
        target: "company",
        target_name: "Acme Corp",
        started_by: null,
        schedule: { id: "s", short_id: 600000001, name: "Nightly" },
      }),
    ];
    respond("GET", "/api/v1/rmm/jobs", 200, { items: jobs, matching: 2 });
    const { router } = renderApp(`/task-history?result=any_failed&company=${ACME.id}`);
    const table = within(await screen.findByRole("table", { name: "Jobs" }));
    const cells = table
      .getAllByRole("row")
      .slice(1)
      .map((r) => within(r).getAllByRole("cell").map((c) => c.textContent));
    expect(cells[0]?.slice(2, 5)).toEqual(["Ada Lovelace", "1 device", "Who: all, token: ••••••"]);
    expect(cells[1]?.slice(2, 5)).toEqual(["Nightly", "Acme Corp", "—"]);
    expect(cells[0]?.at(-1)).toBe("4 s");

    const asked = () => {
      const call = api.GET.mock.calls.filter(([path]) => path === "/api/v1/rmm/jobs").at(-1);
      return call?.[1]?.params?.query ?? {};
    };
    expect(asked()).toMatchObject({ result: "any_failed", company_id: ACME.id });
    const from = Date.parse(asked().from as string);
    expect(Math.abs(Date.now() - 86_400_000 - from)).toBeLessThan(60_000);

    await user.click(screen.getByRole("radio", { name: "Last 7 days" }));
    await user.type(screen.getByLabelText("Search the history"), "nightly");
    await user.click(screen.getByRole("combobox", { name: "Start" }));
    await user.click(await screen.findByRole("option", { name: "Scheduled" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({
        range: "week",
        q: "nightly",
        start: "scheduled",
        result: "any_failed",
        company: ACME.id,
      });
    });
    await waitFor(() => {
      expect(asked()).toMatchObject({ q: "nightly", scheduled: true });
    });
    await user.click(screen.getByRole("button", { name: "Clear" }));
    await waitFor(() => {
      expect(asked()).not.toHaveProperty("q", "nightly");
    });
  });
});

describe("A job", () => {
  const RUNNING = job(1, REPORT, {
    counts: counts({ running: 1, failed: 1 }),
    finished_at: null,
  });
  const runs = [
    run(1, RUNNING, ONE, {
      status: "running",
      exit_code: null,
      finished_at: null,
      rows: [
        { row_id: "a", result: "succeeded", tries: 1, rounds: 1, exit_code: null },
        { row_id: "b", result: "failed", tries: 3, rounds: 1, exit_code: 7 },
      ],
    }),
    run(2, RUNNING, TWO, { status: "failed", exit_code: 7, reason: "exit code 7" }),
  ];

  it("updates live, shows each row's result, and is cancelled and run again", async () => {
    const user = userEvent.setup();
    show(RUNNING, runs);
    respond("POST", "/api/v1/rmm/jobs/{id}/cancel", 200, RUNNING);
    let again: unknown;
    respondWith("POST", "/api/v1/rmm/jobs/{id}/run-again", (body) => {
      again = body;
      return result(201, job(2, REPORT));
    });
    const { router } = renderApp(`/task-history/${String(RUNNING.short_id)}`);
    const table = within(await screen.findByRole("table", { name: "Devices" }));
    const line = (name: string) =>
      within(table.getByRole("link", { name }).closest("tr") as HTMLElement);
    expect(line("ONE").getByText("Running")).toBeTruthy();
    expect(line("TWO").getByText("exit code 7")).toBeTruthy();

    await user.click(line("ONE").getByRole("button", { name: "Rows on ONE" }));
    const rows = within(await table.findByRole("list", { name: "Rows" }));
    expect(rows.getAllByRole("listitem").map((r) => r.textContent)).toEqual([
      "1SucceededLog: Begin",
      "2FailedLog: Middle (3 tries, exit code 7)",
    ]);

    const change = {
      id: runs[0]?.id ?? "",
      job_id: RUNNING.id,
      device_id: ONE.id,
      status: "succeeded",
      exit_code: 0,
      reason: "",
      started_at: RUNNING.created_at,
      finished_at: "2026-03-04T05:08:00Z",
    } as const;
    sendEvent({ type: "runs", runs: [change] });
    sendEvent({
      type: "job_counts",
      job_id: RUNNING.id,
      counts: counts({ succeeded: 1, failed: 1 }),
    });
    expect(await line("ONE").findByText("Succeeded")).toBeTruthy();
    expect(line("ONE").getByText("2 min")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Succeeded 1" })).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(api.POST).toHaveBeenCalledWith("/api/v1/rmm/jobs/{id}/cancel", expect.anything());

    // Secrets are not kept, so it asks for them.
    await user.click(screen.getByRole("button", { name: "Run Again on Failed" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Run Again on Failed" }));
    await user.type(await dialog.findByLabelText(/^token/), "s3cret");
    expect(dialog.queryByLabelText(/^Who/)).toBeNull();
    await user.click(dialog.getByRole("button", { name: "Run Again" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/task-history/500000002");
    });
    expect(again).toEqual({
      parameters: [{ name: "token", value: "s3cret" }],
      wait_seconds: 86_400,
    });
  });

  it("streams a run's output, each line marked with its row", async () => {
    show(RUNNING, runs);
    respond("GET", "/api/v1/rmm/runs/{id}/output", 200, {
      pieces: [{ position: 0, row_id: "a", text: "one\ntwo\n" }],
      bytes: 8,
      removed: false,
    });
    const id = runs[0]?.id ?? "";
    renderApp(`/task-history/${String(RUNNING.short_id)}/${id}`);
    const output = await screen.findByRole("log", { name: "Output" });
    await waitFor(() => {
      expect(output.textContent).toBe("1\n1one\ntwo\n");
    });
    sendEvent({ type: "reset" });
    await waitFor(() => {
      expect(api.POST).toHaveBeenCalledWith("/api/v1/rmm/runs/watch", { body: { run_ids: [id] } });
    });
    sendEvent({
      type: "run_output",
      run_id: id,
      pieces: [
        { position: 4, row_id: "a", text: "two\n" },
        { position: 8, row_id: "b", text: "three\n" },
      ],
    });
    await waitFor(() => {
      expect(output.textContent).toBe("1\n1one\ntwo\n2three\n");
    });
  });
});

describe("A device's page", () => {
  it("lists what ran on it, and opens a terminal in a tab of its own", async () => {
    const user = userEvent.setup();
    const online = {
      ...ONE,
      agents: { ...ONE.agents, rmm: { ...ONE.agents.rmm, online: true } },
    };
    respond("GET", "/api/v1/rmm/devices/{id}", 200, online);
    respond("GET", "/api/v1/rmm/devices/{id}/hardware", 200, { hardware: null, reported_at: null });
    respond("GET", "/api/v1/rmm/devices/{id}/metrics", 200, { items: [] });
    respond("POST", "/api/v1/rmm/devices/{id}/watch", 204);
    respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
    respond("GET", "/api/v1/rmm/devices/{id}/runs", 200, {
      items: [run(1, job(1, REPORT), ONE, { scheduled: true, started_by: "Nightly" })],
    });
    renderApp(`/devices/${String(ONE.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Tasks" }));
    const table = within(await screen.findByRole("table", { name: "Tasks" }));
    expect(table.getByText(/Nightly/).textContent).toBe("Nightly (scheduled)");
    await user.click(screen.getByRole("button", { name: "Remote for ONE" }));
    const terminal = await screen.findByRole("menuitem", { name: "Terminal" });
    expect(terminal.getAttribute("href")).toBe(`/devices/${String(ONE.short_id)}/terminal`);
    expect(terminal.getAttribute("target")).toBe("_blank");
  });
});
