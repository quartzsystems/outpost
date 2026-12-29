// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { readKbs } from "../exclusions/kbs";
import type { Exclusion } from "../exclusions/queries";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, DEPOT, device, OFFICE, site } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, companyPage, GRACE, renderApp, signIn } from "../test/render";
import type { DeviceUpdate, UpdateInstall, UpdateSummary } from "./queries";
import { statusesOf, statusSearch, updateSearch } from "./search";
import { codeText, summaryText } from "./words";

vi.mock("../api/client", () => import("../test/apiMock"));

// The page is loaded when it is first shown, which takes a while on a busy
// machine.
beforeAll(async () => {
  await import("../devices/DevicePage");
}, 60_000);

const PC = device(1, "FRONT-DESK", {
  policy: {
    ...device(1, "x").policy,
    updates: { id: "p", short_id: 300000009, name: "Desktops" },
  },
  patching: {
    available: true,
    installed: 6,
    pending: 3,
    missing: 1,
    compliance: 60,
    restart_pending_since: "2026-03-04T05:06:00Z",
    assessed_at: "2026-03-05T01:00:00Z",
  },
});
const LINUX = device(2, "web-1", { os_family: "linux", device_type: "server" });

function update(n: number, over: Partial<DeviceUpdate> = {}): DeviceUpdate {
  return {
    id: `0192f0c4-0000-7000-8000-00000000010${String(n)}`,
    kb: 5_000_000 + n,
    title: `Update number ${String(n)}`,
    classification: "security_updates",
    severity: "Critical",
    released_at: null,
    support_url: "",
    status: "pending",
    status_since: "2026-03-05T01:00:00Z",
    restart_needed: false,
    installable: true,
    installed_by: null,
    installer: null,
    failed_at: null,
    error_code: null,
    error: "",
    excluded_by: [],
    device_id: PC.id,
    device_short_id: PC.short_id,
    device_name: PC.name,
    device_friendly_name: PC.friendly_name,
    company: PC.company,
    site_name: OFFICE.name,
    ...over,
  };
}

const NEEDED = update(1);
const DONE = update(2, {
  status: "installed",
  installable: false,
  installed_by: "manual",
  installer: "Ada Lovelace",
});
const KEPT = update(3, { status: "excluded", excluded_by: ["Printers"] });

const INSTALL: UpdateInstall = {
  id: "i1",
  update_id: NEEDED.id,
  kb: NEEDED.kb,
  title: NEEDED.title,
  classification: "security_updates",
  severity: "Critical",
  support_url: "",
  device_id: PC.id,
  device_short_id: PC.short_id,
  device_name: PC.name,
  device_archived: false,
  company: PC.company,
  site_name: OFFICE.name,
  installed_by: "policy",
  installer: null,
  started_at: "2026-03-05T01:00:00Z",
  finished_at: "2026-03-05T01:05:00Z",
  result: "failed",
  error_code: -2_145_124_318,
  error: "It broke.",
  restart_needed: false,
  restarted: false,
};

const SUMMARY: UpdateSummary = {
  available: true,
  policy: { id: "p", short_id: 300000009, name: "Desktops" },
  automation_wanted: true,
  applied: true,
  automation: true,
  restored_at: null,
  held: [],
  settings_problem: "",
  assessed_at: "2026-03-05T01:00:00Z",
  assessment_failed_at: null,
  error_code: null,
  error: "",
  restart_pending_since: "2026-03-04T05:06:00Z",
  next_assessment_at: "2026-03-06T01:00:00Z",
  next_download_at: "2026-03-06T02:00:00Z",
  next_install_at: "2026-03-06T03:00:00Z",
  next_feature_install_at: null,
  next_restart_at: null,
  updates: { installed: 6, pending: 3, missing: 1, not_deployed: 2, excluded: 1 },
  compliance: 60,
  progress: null,
  orders: [],
};

let queries: Record<string, unknown>[];
let installed: unknown[];
let jobs: unknown[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  queries = [];
  installed = [];
  jobs = [];
  respond("GET", "/api/v1/rmm/devices", 200, { items: [PC, LINUX], matching: 2, total: 2 });
  respond("GET", "/api/v1/rmm/devices/{id}", 200, PC);
  respond("GET", "/api/v1/rmm/devices/{id}/updates", 200, SUMMARY);
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, { items: [] });
  respond("POST", "/api/v1/rmm/devices/{id}/watch", 204);
  respondWith("GET", "/api/v1/rmm/updates", (_body, request) => {
    queries.push(request.params?.query ?? {});
    return result(200, { items: [NEEDED, DONE, KEPT], matching: 3 });
  });
  respondWith("GET", "/api/v1/rmm/update-history", (_body, request) => {
    queries.push(request.params?.query ?? {});
    return result(200, { items: [INSTALL], matching: 1 });
  });
  respondWith("POST", "/api/v1/rmm/updates/install", (body) => {
    installed.push(body);
    return result(201, { runs: 1, offline: 0, skipped: 0, skipped_devices: [] });
  });
  respond("POST", "/api/v1/rmm/patching/jobs/preview", 200, {
    runs: 1,
    offline: 1,
    skipped: 1,
    skipped_devices: [
      { device_id: LINUX.id, name: "web-1", reason: "it does not run Windows" },
    ],
  });
  respondWith("POST", "/api/v1/rmm/patching/jobs", (body) => {
    jobs.push(body);
    return result(201, { runs: 1, offline: 0, skipped: 0, skipped_devices: [] });
  });
  respond("GET", "/api/v1/rmm/groups", 200, { items: [] });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE), site(DEPOT)]);
});

const headers = (table: HTMLElement) =>
  within(table)
    .getAllByRole("columnheader")
    .map((h) => h.getAttribute("aria-label") ?? h.textContent);

const last = () => queries.at(-1);

describe("Updates", () => {
  it("starts with Pending and Missing, and installs what is chosen", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/updates");
    const table = await screen.findByRole("table", { name: "Updates" });
    expect(headers(table)).toEqual([
      "Select",
      "KB",
      "Title",
      "Device",
      "Company",
      "Site",
      "Status",
      "Classification",
      "Severity",
      "Installed By",
    ]);
    expect(last()).toMatchObject({ status: "pending,missing", sort: "since", order: "desc" });
    expect(within(table).getByText("Manual (Ada Lovelace)")).toBeTruthy();

    // What is there already cannot be installed.
    const box = (n: number) =>
      within(table).getByRole<HTMLInputElement>("checkbox", {
        name: `Select Update number ${String(n)} on FRONT-DESK`,
      });
    expect(box(2).disabled).toBe(true);
    await user.click(box(1));
    await user.click(box(3));
    await user.click(screen.getByRole("button", { name: "Install" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Install Updates" }));
    // Whoever installs an excluded one is told which exclusion names it.
    expect(dialog.getByText("Update number 3, by Printers")).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Install Anyway" }));
    await waitFor(() => {
      expect(installed).toEqual([
        {
          updates: [
            { device_id: PC.id, update_id: NEEDED.id },
            { device_id: PC.id, update_id: KEPT.id },
          ],
          wait_seconds: 86_400,
        },
      ]);
    });

    await user.click(within(table).getByRole("button", { name: "Title" }));
    await waitFor(() => {
      expect(last()).toMatchObject({ sort: "title", order: "asc" });
    });
    expect(router.state.location.search).toMatchObject({ sort: "title", order: "asc" });
  });

  it("groups by update, and keeps its filters in the address", async () => {
    const user = userEvent.setup();
    let grouped: unknown;
    respondWith("GET", "/api/v1/rmm/updates/grouped", (_body, request) => {
      grouped = request.params?.query;
      const devices = { installed: 4, pending: 5, missing: 7, not_deployed: 0, excluded: 0 };
      return result(200, { items: [{ ...NEEDED, devices }], matching: 1 });
    });
    const { router } = renderApp(
      "/updates?status=missing&classification=drivers,updates&type=server",
    );
    await screen.findByRole("table", { name: "Updates" });
    expect(last()).toMatchObject({
      status: "missing",
      classification: "updates,drivers",
      device_type: "server",
    });
    await user.click(screen.getByRole("switch", { name: "Group by update" }));
    const table = await screen.findByRole("table", { name: "Updates" });
    await waitFor(() => {
      expect(headers(screen.getByRole("table", { name: "Updates" }))).toEqual([
        "KB",
        "Title",
        "Classification",
        "Severity",
        "Installed",
        "Pending",
        "Missing",
      ]);
    });
    expect(table).toBeTruthy();
    expect(screen.getByRole("cell", { name: "7" })).toBeTruthy();
    expect(grouped).toMatchObject({ status: "missing" });
    expect(router.state.location.search).toMatchObject({ grouped: true });
  });

  it("is only to read without the permission", async () => {
    signIn(GRACE);
    renderApp("/updates");
    const table = await screen.findByRole("table", { name: "Updates" });
    expect(headers(table)).not.toContain("Select");
    expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
  });

  it("knows its statuses from the address and back", () => {
    expect(statusesOf(updateSearch({}))).toEqual(["pending", "missing"]);
    expect(statusesOf(updateSearch({ status: "all" }))).toEqual([]);
    expect(statusesOf(updateSearch({ status: "excluded,nonsense" }))).toEqual(["excluded"]);
    expect(statusSearch(["missing", "pending"])).toBeUndefined();
    expect(statusSearch([])).toBe("all");
    expect(statusSearch(["installed"])).toBe("installed");
  });
});

describe("Update History", () => {
  it("lists the installs of the last 30 days, and filters them", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/update-history?by=policy");
    const table = await screen.findByRole("table", { name: "Update History" });
    expect(headers(table)).toEqual([
      "KB",
      "Title",
      "Device",
      "Company",
      "Site",
      "Classification",
      "Result",
      "Installed By",
      "Finished",
    ]);
    expect(within(table).getByText("0x80240022: It broke.")).toBeTruthy();
    const from = new Date(last()?.from as string).getTime();
    expect(Math.abs(Date.now() - 30 * 86_400_000 - from)).toBeLessThan(60_000);
    expect(last()).toMatchObject({ installed_by: "policy" });
    await user.click(screen.getByRole("radio", { name: "Last 7 days" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ range: "week", by: "policy" });
    });
  });
});

describe("a device's Patching tab", () => {
  async function open() {
    const user = userEvent.setup();
    const app = renderApp(`/devices/${String(PC.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Patching" }));
    return { user, ...app };
  }

  it("shows the three widgets and the updates, and filters by the chart", async () => {
    const { user } = await open();
    const chart = within(await screen.findByRole("region", { name: "OS Patch Policy Compliance" }));
    expect(chart.getByText("60%")).toBeTruthy();
    const schedule = within(screen.getByRole("region", { name: "OS Patching Schedule Summary" }));
    expect(schedule.getByText("Not scheduled")).toBeTruthy();
    const summary = within(screen.getByRole("region", { name: "Summary" }));
    expect(summary.getByText("None scheduled")).toBeTruthy();
    expect(screen.getByText(/^A restart is pending since/)).toBeTruthy();
    const table = await screen.findByRole("table", { name: "Policy Updates" });
    expect(headers(table)).toEqual([
      "Select",
      "KB",
      "Title",
      "Status",
      "Classification",
      "Severity",
      "Installed By",
    ]);
    expect(last()).toMatchObject({ device_id: PC.id });
    expect(last()?.status).toBeUndefined();
    await user.click(chart.getByRole("button", { name: "Missing 1" }));
    await waitFor(() => {
      expect(last()).toMatchObject({ status: "missing" });
    });

    await user.click(screen.getByRole("tab", { name: "Update History" }));
    const history = await screen.findByRole("table", { name: "Update History" });
    expect(headers(history)).toContain("Result");
    expect(headers(history)).not.toContain("Device");
  });

  it("restarts after asking, and shows what it does", async () => {
    const { user } = await open();
    await user.click(await screen.findByRole("button", { name: "Restart" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Restart" }));
    expect(await dialog.findByText("web-1: it does not run Windows")).toBeTruthy();
    expect(dialog.getByText("FRONT-DESK")).toBeTruthy();
    // It is offline, and nobody expects a restart the day after.
    const button = dialog.getByRole<HTMLButtonElement>("button", { name: "Restart" });
    expect(button.disabled).toBe(true);
    await user.click(dialog.getByRole("combobox", { name: "Wait for Offline Devices" }));
    await user.click(await screen.findByRole("option", { name: "1 hour" }));
    await user.click(button);
    await waitFor(() => {
      expect(jobs).toEqual([
        { action: "restart", device_ids: [PC.id], delay_seconds: 0, wait_seconds: 3600 },
      ]);
    });

    sendEvent({
      type: "update_progress",
      device_id: PC.id,
      progress: { kind: "installing", title: "Update number 1", done: 1, total: 5 },
    });
    expect(await screen.findByText("Installing 2 of 5: Update number 1")).toBeTruthy();
  });

  it("says why nothing is patched, and what to change", async () => {
    respond("GET", "/api/v1/rmm/devices/{id}/updates", 200, {
      ...SUMMARY,
      policy: null,
      automation_wanted: false,
      restart_pending_since: null,
      compliance: null,
      updates: { installed: 0, pending: 0, missing: 0, not_deployed: 0, excluded: 0 },
    });
    await open();
    expect(await screen.findByText(/No update policy applies/)).toBeTruthy();
    expect(screen.getByText(/the default, for the site Office/)).toBeTruthy();
    expect(screen.getByText("Update automation is off.")).toBeTruthy();
  });

  it("offers nothing to who may not", async () => {
    signIn(GRACE);
    await open();
    await screen.findByRole("table", { name: "Policy Updates" });
    for (const name of ["Run Assessment", "Install Updates Now", "Restart", "Install"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });
});

describe("Devices", () => {
  it("have a tab with how their updates stand, and are assessed from Manage", async () => {
    const user = userEvent.setup();
    renderApp("/devices");
    await user.click(await screen.findByRole("tab", { name: "Patching" }));
    const table = await screen.findByRole("table", { name: "Devices" });
    expect(headers(table)).toEqual([
      "Select",
      "Status",
      "Name",
      "Friendly Name",
      "Company",
      "Site",
      "OS",
      "Compliance",
      "Pending",
      "Missing",
      "Restart Pending",
      "Last Assessed",
      "Update Policy",
    ]);
    expect(within(table).getByText("60%")).toBeTruthy();
    expect(within(table).getByRole("link", { name: "Desktops" })).toBeTruthy();

    await user.click(within(table).getByRole("checkbox", { name: "Select all shown" }));
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Run Assessment" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Run Assessment" }));
    expect(
      await dialog.findByText("On 1 device. 1 is offline and will do it when it returns."),
    ).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Run Assessment" }));
    await waitFor(() => {
      expect(jobs).toHaveLength(1);
    });
    expect(jobs[0]).toMatchObject({ action: "assess", device_ids: [PC.id, LINUX.id] });
  });
});

describe("Exclusions", () => {
  const PRINTERS: Exclusion = {
    id: "0192f0c4-0000-7000-8000-000000000201",
    short_id: 500000001,
    name: "Printers",
    note: "Breaks printing.",
    kbs: [5_034_441],
    everywhere: false,
    assignments: [
      {
        kind: "company",
        id: ACME.id,
        name: ACME.name,
        company_id: ACME.id,
        company_name: ACME.name,
      },
    ],
    hidden_assignments: 0,
    can_manage: true,
    created_by: { id: ADA.id, name: "Ada Lovelace" },
    created_at: "2026-03-01T00:00:00Z",
    updated_at: "2026-03-01T00:00:00Z",
  };
  const OTHERS: Exclusion = {
    ...PRINTERS,
    id: "0192f0c4-0000-7000-8000-000000000202",
    name: "Others",
    can_manage: false,
    hidden_assignments: 2,
  };

  beforeEach(() => {
    respond("GET", "/api/v1/rmm/exclusions", 200, { items: [PRINTERS, OTHERS] });
    respond("GET", "/api/v1/rmm/site-packages", 200, { items: [] });
  });

  it("has its four columns, adds, edits and deletes", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    respondWith("POST", "/api/v1/rmm/exclusions", (body) => {
      sent.push(body);
      return result(201, PRINTERS);
    });
    respondWith("PUT", "/api/v1/rmm/exclusions/{id}", (body) => {
      sent.push(body);
      return result(200, PRINTERS);
    });
    respondWith("POST", "/api/v1/rmm/exclusions/delete", (body) => {
      sent.push(body);
      return result(204);
    });
    renderApp("/exclusions");
    const table = await screen.findByRole("table", { name: "Exclusions" });
    expect(headers(table)).toEqual(["Select", "Name", "Created By", "Date Created"]);

    await user.click(screen.getByRole("button", { name: "Add" }));
    let dialog = within(await screen.findByRole("dialog", { name: "Add Exclusion" }));
    expect(dialog.getByText("Without an assignment it applies nowhere.")).toBeTruthy();
    await user.type(dialog.getByLabelText("Name"), "New");
    await user.type(dialog.getByLabelText("KB Numbers"), "KB5034441, oops");
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(dialog.getByText('"oops" is not a KB number.')).toBeTruthy();
    await user.type(dialog.getByLabelText("KB Numbers"), "{Backspace>4/}5034442");
    await user.click(dialog.getByRole("switch", { name: "All companies" }));
    await user.click(dialog.getByRole("button", { name: "Add" }));
    await waitFor(() => {
      expect(sent).toEqual([
        { name: "New", note: "", kbs: ["5034441", "5034442"], everywhere: true, assignments: [] },
      ]);
    });

    await user.click(within(table).getByRole("button", { name: "Printers" }));
    dialog = within(await screen.findByRole("dialog", { name: "Edit Exclusion" }));
    expect(dialog.getByRole("tab", { name: "Companies (1)" })).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(sent.at(-1)).toMatchObject({
        name: "Printers",
        assignments: [{ kind: "company", id: ACME.id }],
      });
    });

    // Only with access to all it is assigned to.
    const others = within(table).getByRole<HTMLInputElement>("checkbox", { name: "Select Others" });
    expect(others.disabled).toBe(true);
    await user.click(within(table).getByRole("checkbox", { name: "Select Printers" }));
    await user.click(screen.getByRole("button", { name: "Delete" }));
    dialog = within(await screen.findByRole("dialog", { name: "Delete Exclusion" }));
    await user.click(dialog.getByRole("button", { name: "Delete" }));
    await waitFor(() => {
      expect(sent.at(-1)).toEqual({ ids: [PRINTERS.id] });
    });
  });

  it("reads KB numbers however they are written", () => {
    expect(readKbs("KB1, kb2\n3;3  4")).toEqual({ kbs: ["1", "2", "3", "4"], wrong: null });
    expect(readKbs("KB1 KBx").wrong).toBe("KBx");
  });
});

describe("words", () => {
  it("say codes and counts as people know them", () => {
    expect(codeText(-2_145_124_318)).toBe("0x80240022");
    expect(codeText(1603)).toBe("0x00000643");
    const s = { runs: 5, offline: 2, skipped: 0, skipped_devices: [] };
    expect(summaryText(s, false)).toBe("On 3 devices. 2 are offline and will be left out.");
  });
});
