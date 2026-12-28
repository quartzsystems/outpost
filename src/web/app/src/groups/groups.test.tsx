// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, device, OFFICE } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, companyPage, GRACE, renderApp, signIn } from "../test/render";
import type { DeviceGroupDetail, GroupCondition, GroupRules } from "./queries";
import { conditionOf, draftRules, FIELDS, newDraft, rulesOf } from "./rules";

vi.mock("../api/client", () => import("../test/apiMock"));

const rules = (...conditions: GroupCondition[]): GroupRules => ({
  format: 1,
  match: "all",
  conditions,
  groups: [],
});

function group(n: number, name: string, over: Partial<DeviceGroupDetail> = {}): DeviceGroupDetail {
  return {
    id: `0192f0c4-0000-7000-8000-000000000c0${String(n)}`,
    short_id: 700000000 + n,
    name,
    description: "",
    kind: "static",
    scope: { kind: "all" },
    company_id: null,
    company_name: null,
    site_name: null,
    devices: n,
    created_by: { id: ADA.id, name: "Ada Lovelace" },
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    rules: null,
    names: [],
    ...over,
  };
}

const CHOSEN = group(1, "Chosen", {
  scope: { kind: "company", company_id: ACME.id },
  company_id: ACME.id,
  company_name: ACME.name,
});
const FIREFOX = group(2, "Firefox", {
  kind: "dynamic",
  rules: rules({
    field: "software",
    op: "has",
    name_op: "contains",
    name: "Firefox",
    version: null,
  }),
});
const FRONT = device(1, "FRONT-DESK");

let asked: Record<string, unknown>[];
let sent: { path: string; body: unknown }[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  asked = [];
  sent = [];
  respond("GET", "/api/v1/rmm/groups", 200, { items: [CHOSEN, FIREFOX] });
  respondWith("GET", "/api/v1/rmm/groups/{id}", (_body, request) => {
    const found = [CHOSEN, FIREFOX].find((g) => String(g.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
  });
  respond("GET", "/api/v1/rmm/groups/{id}/used-by", 200, {
    items: [{ kind: "scheduled_task", id: "t", short_id: 600000001, name: "Nightly" }],
  });
  respondWith("GET", "/api/v1/rmm/devices", (_body, request) => {
    asked.push(request.params?.query ?? {});
    return result(200, { items: [FRONT], matching: 1, total: 1 });
  });
  respond("POST", "/api/v1/rmm/groups/preview", 200, { matching: 21, items: [FRONT] });
  for (const path of [
    "/api/v1/rmm/groups/{id}/devices",
    "/api/v1/rmm/groups/{id}/devices/remove",
  ]) {
    respondWith("POST", path, (body) => {
      sent.push({ path, body });
      return result(204);
    });
  }
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
});

describe("The rules of a group", () => {
  it("come back from the editor as they were", () => {
    const all: GroupCondition[] = [
      { field: "company", op: "is_not", id: ACME.id },
      { field: "site", op: "is", id: OFFICE.id },
      { field: "name", op: "starts_with", value: "SRV" },
      { field: "operating_system", op: "is", value: "windows" },
      { field: "os_name", op: "at_least", value: "Windows 11" },
      { field: "device_type", value: "server" },
      { field: "virtual", value: false },
      { field: "architecture", value: "x86_64" },
      { field: "model", op: "contains", value: "Latitude" },
      { field: "memory", op: "below", value: 8 },
      {
        field: "software",
        op: "has",
        name_op: "is",
        name: "7-Zip",
        version: { op: "below", value: "24.0" },
      },
      { field: "software", op: "does_not_have", name_op: "contains", name: "a", version: null },
      { field: "agent_version", op: "below", value: "0.4.0" },
      { field: "restart_pending", value: true },
      { field: "last_seen", op: "not_within", days: 30 },
      { field: "update_compliance", op: "below", value: 90 },
      { field: "update_policy", op: "is", id: "p" },
      { field: "package", op: "is_not", id: "k" },
      { field: "group", op: "is", id: CHOSEN.id },
    ];
    const whole: GroupRules = {
      ...rules(...all),
      groups: [{ match: "any", conditions: all.slice(0, 2) }],
    };
    expect(rulesOf(draftRules(whole))).toEqual(whole);
  });

  it("wait for what is missing", () => {
    for (const field of Object.keys(FIELDS) as (keyof typeof FIELDS)[]) {
      expect(conditionOf(newDraft(field)) !== null, field).toBe(FIELDS[field].value === "none");
    }
    expect(conditionOf({ ...newDraft("update_compliance"), value: "101" })).toBeNull();
    expect(conditionOf({ ...newDraft("agent_version"), value: "new" })).toBeNull();
    expect(rulesOf({ match: "all", conditions: [], groups: [] })).toBeNull();
  });
});

describe("Groups", () => {
  it("lists them, filters them, and deletes the selected ones", async () => {
    const user = userEvent.setup();
    const deleted: unknown[] = [];
    respondWith("DELETE", "/api/v1/rmm/groups/{id}", (_body, request) => {
      deleted.push(request.params?.path?.id);
      return result(409, { code: "group_in_use", detail: "In use by Nightly.", status: 409 });
    });
    renderApp("/groups");
    const table = within(await screen.findByRole("table", { name: "Groups" }));
    const row = table.getByRole("link", { name: "Chosen" }).closest("tr") as HTMLElement;
    expect(
      within(row)
        .getAllByRole("cell")
        .slice(1, 6)
        .map((c) => c.textContent),
    ).toEqual(["Chosen", "Static", ACME.name, "1", "Ada Lovelace"]);
    await user.type(screen.getByRole("textbox", { name: "Search groups" }), "fire");
    expect(table.queryByRole("link", { name: "Chosen" })).toBeNull();
    await user.click(table.getByRole("checkbox", { name: "Select Firefox" }));
    await user.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Delete Group" }));
    await user.click(dialog.getByRole("button", { name: "Delete" }));
    expect(await dialog.findByText(/In use by Nightly/)).toBeTruthy();
    expect(deleted).toEqual([FIREFOX.id]);
  });

  it("adds a dynamic group, with what its rules match beside them", async () => {
    const user = userEvent.setup();
    let body: unknown;
    respondWith("POST", "/api/v1/rmm/groups", (b) => {
      body = b;
      return result(201, FIREFOX);
    });
    const { router } = renderApp("/groups");
    await screen.findByRole("table", { name: "Groups" });
    await user.click(screen.getByRole("button", { name: "Add" }));
    await user.click(await screen.findByRole("menuitem", { name: "Dynamic Group" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Dynamic Group" }));
    await user.type(dialog.getByLabelText("Name", { selector: "input[maxlength='100']" }), "Desks");
    expect(dialog.getByText(/Complete every condition/)).toBeTruthy();
    await user.type(dialog.getByLabelText("Value"), "desk");
    expect(await dialog.findByText("21 devices")).toBeTruthy();
    expect(dialog.getByText("And 20 more.")).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/groups/${String(FIREFOX.short_id)}`);
    });
    expect(body).toEqual({
      name: "Desks",
      description: "",
      scope: { kind: "all" },
      rules: rules({ field: "name", op: "contains", value: "desk" }),
    });
  });

  it("shows a group's devices and what uses it, and takes devices out", async () => {
    const user = userEvent.setup();
    renderApp(`/groups/${String(CHOSEN.short_id)}`);
    const table = within(await screen.findByRole("table", { name: "Devices" }));
    expect(asked[0]?.group_id).toBe(CHOSEN.id);
    await user.click(table.getByRole("checkbox", { name: "Select FRONT-DESK" }));
    await user.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => {
      expect(sent).toEqual([
        {
          path: "/api/v1/rmm/groups/{id}/devices/remove",
          body: { device_ids: [FRONT.id] },
        },
      ]);
    });
    expect(screen.queryByRole("tab", { name: "Rules" })).toBeNull();
    await user.click(screen.getByRole("tab", { name: "Used By" }));
    expect(await screen.findByRole("link", { name: "Nightly" })).toBeTruthy();
  });

  it("offers no changes to those who may not make them", async () => {
    signIn({ ...GRACE, role: "technician", all_companies: false });
    renderApp(`/groups/${String(FIREFOX.short_id)}`);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("tab", { name: "Rules" }));
    expect(await screen.findByText("21 devices")).toBeTruthy();
    for (const name of ["Edit", "Delete", "Save", "Add Condition"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });
});

describe("Devices and groups", () => {
  it("filters by a group, which the address remembers", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/devices");
    await screen.findByRole("table", { name: "Devices" });
    await user.click(screen.getByRole("button", { name: "Filters" }));
    await user.click(await screen.findByRole("combobox", { name: "Group" }));
    await user.click(await screen.findByRole("option", { name: "Firefox" }));
    await waitFor(() => {
      expect(router.state.location.search).toEqual({ group: FIREFOX.id });
    });
    await waitFor(() => {
      expect(asked.at(-1)?.group_id).toBe(FIREFOX.id);
    });
    const before = asked.length;
    sendEvent({ type: "group_members", group_ids: [FIREFOX.id] });
    await waitFor(
      () => {
        expect(asked.length).toBeGreaterThan(before);
      },
      { timeout: 3000 },
    );
  });

  it("puts the selected ones into a static group that can hold them", async () => {
    const user = userEvent.setup();
    renderApp("/devices");
    const table = within(await screen.findByRole("table", { name: "Devices" }));
    await user.click(table.getByRole("checkbox", { name: "Select FRONT-DESK" }));
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Add to Group" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add to Group" }));
    await user.click(await dialog.findByRole("combobox", { name: "Group" }));
    const option = await screen.findByRole("option", { name: "Chosen" });
    expect(screen.queryByRole("option", { name: "Firefox" })).toBeNull();
    await user.click(option);
    await user.click(dialog.getByRole("button", { name: "Add" }));
    await waitFor(() => {
      expect(sent).toEqual([
        { path: "/api/v1/rmm/groups/{id}/devices", body: { device_ids: [FRONT.id] } },
      ]);
    });
  });
});
