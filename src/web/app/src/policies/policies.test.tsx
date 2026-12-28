// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, DEPOT, device, OFFICE, site } from "../test/devices";
import { ADA, GRACE, companyPage, renderApp, signIn } from "../test/render";
import type { PolicyView, SavePolicy } from "./queries";
import { describeCheck, newId } from "./words";

vi.mock("../api/client", () => import("../test/apiMock"));

const POLICY = "0192f0c4-0000-7000-8000-0000000000f";

function policy(n: number, name: string, over: Partial<PolicyView> = {}): PolicyView {
  return {
    id: `${POLICY}${String(n)}`,
    short_id: 300000000 + n,
    name,
    description: "",
    version: 1,
    is_default: false,
    is_built_in: false,
    monitoring: {
      email: true,
      checks: [
        {
          id: "0192f0c4-0000-7000-8000-0000000000c1",
          name: "High CPU usage",
          severity: "warning",
          enabled: true,
          kind: "cpu",
          percent: 90,
          minutes: 15,
        },
      ],
    },
    remote_access: true,
    patching: false,
    scripts: true,
    terminal: true,
    usage: { companies: 0, sites: 0, devices: 0 },
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    ...over,
  };
}

const DEFAULT = policy(1, "Default", { is_default: true, is_built_in: true });
const SERVERS = policy(2, "Servers", {
  description: "For the machine room",
  usage: { companies: 1, sites: 2, devices: 3 },
});

beforeEach(() => {
  resetApi();
  signIn(ADA);
  respond("GET", "/api/v1/rmm/policies", 200, { items: [DEFAULT, SERVERS] });
  respondWith("GET", "/api/v1/rmm/policies/{id}", (_body, request) => {
    const found = [DEFAULT, SERVERS].find((p) => String(p.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
  });
  respond("GET", "/api/v1/rmm/policies/{id}/assignments", 200, {
    items: [
      {
        target: "site",
        id: OFFICE.id,
        name: "Office",
        company_id: ACME.id,
        company_short_id: ACME.short_id,
        company_name: ACME.name,
        device_short_id: null,
      },
    ],
  });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, {
    ...ACME,
    primary_site: null,
  });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE), site(DEPOT)]);
});

describe("Policies", () => {
  it("lists them with their use, and copies one into a new one", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("POST", "/api/v1/rmm/policies", (body) => {
      sent = body as SavePolicy;
      return result(201, SERVERS);
    });
    const { router } = renderApp("/policies");
    const table = within(await screen.findByRole("table", { name: "Policies" }));
    const row = within(table.getByRole("link", { name: "Servers" }).closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent)).toEqual([
      "Servers",
      "For the machine room",
      "1",
      "2",
      "3",
    ]);

    await user.click(screen.getByRole("button", { name: "New Policy" }));
    const dialog = within(await screen.findByRole("dialog", { name: "New Policy" }));
    await user.type(dialog.getByLabelText("Name"), "Desktops");
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/policies/${String(SERVERS.short_id)}`);
    });
    expect(sent).toMatchObject({
      name: "Desktops",
      remote_access: true,
      patching: false,
    });
    const [copy] = sent?.monitoring.checks ?? [];
    expect(copy?.name).toBe("High CPU usage");
    expect(copy?.id).not.toBe(DEFAULT.monitoring.checks[0]?.id);
  });

  it("edits a policy's checks and shows where it is assigned", async () => {
    const user = userEvent.setup();
    let sent: SavePolicy | undefined;
    respondWith("PUT", "/api/v1/rmm/policies/{id}", (body) => {
      sent = body as SavePolicy;
      return result(200, { ...SERVERS, ...sent, version: 2 });
    });
    renderApp(`/policies/${String(SERVERS.short_id)}`);
    const checks = within(await screen.findByRole("table", { name: "Checks" }));
    expect(checks.getByText("Above 90% for 15 minutes")).toBeTruthy();
    expect(screen.getByText(/Patching arrives in a later release/)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Add Check" }));
    let dialog = within(await screen.findByRole("dialog", { name: "Add Check" }));
    await user.click(dialog.getByRole("combobox", { name: "Check" }));
    await user.click(await screen.findByRole("option", { name: "Disk Space" }));
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(await dialog.findByText("Enter a name.")).toBeTruthy();
    await user.type(dialog.getByLabelText("Name"), "Nearly full");
    await user.click(dialog.getByRole("button", { name: "Add" }));
    expect(await checks.findByText("Any volume under 10% free")).toBeTruthy();

    await user.click(checks.getByRole("button", { name: "Edit High CPU usage" }));
    dialog = within(await screen.findByRole("dialog", { name: "Edit Check" }));
    const minutes = dialog.getByLabelText("For Minutes");
    await user.clear(minutes);
    await user.type(minutes, "5");
    await user.click(dialog.getByRole("button", { name: "Done" }));
    expect(await checks.findByText("Above 90% for 5 minutes")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(sent?.monitoring.checks).toMatchObject([
      { id: SERVERS.monitoring.checks[0]?.id, kind: "cpu", minutes: 5 },
      {
        kind: "disk",
        name: "Nearly full",
        free: 10,
        unit: "percent",
        volumes: "all",
      },
    ]);

    await user.click(screen.getByRole("tab", { name: "Assignments" }));
    const assigned = within(await screen.findByRole("table", { name: "Assignments" }));
    expect(assigned.getByText("Office")).toBeTruthy();
  });

  it("offers neither deleting nor changing what may not be", async () => {
    renderApp(`/policies/${String(DEFAULT.short_id)}`);
    await screen.findByRole("table", { name: "Checks" });
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Make Default" })).toBeNull();
  });

  it("is only to read without the permission, or without every company", async () => {
    signIn({ ...GRACE, role: "manager", all_companies: false });
    renderApp(`/policies/${String(SERVERS.short_id)}`);
    await screen.findByRole("table", { name: "Checks" });
    for (const name of ["Save", "Add Check", "Delete", "Make Default"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });

  it("shows and changes the policy of a company and its sites", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    const from = (p: PolicyView, source: string) => ({
      id: p.id,
      short_id: p.short_id,
      name: p.name,
      source,
    });
    respond("GET", "/api/v1/rmm/companies/{id}/policies", 200, {
      company: from(DEFAULT, "default"),
      sites: [
        { site_id: OFFICE.id, policy: from(SERVERS, "site") },
        { site_id: DEPOT.id, policy: from(DEFAULT, "default") },
      ],
    });
    respondWith("PUT", "/api/v1/rmm/sites/{id}/policy", (body, request) => {
      sent.push([request.params?.path?.id, body]);
      return result(204);
    });
    renderApp(`/companies/${String(ACME.short_id)}/policies`);
    const own = await screen.findByRole<HTMLInputElement>("combobox", {
      name: `Policy of ${ACME.name}`,
    });
    expect(own.value).toBe("Inherit (Default)");
    const office = screen.getByRole<HTMLInputElement>("combobox", {
      name: "Policy of Office",
    });
    expect(office.value).toBe("Servers");
    await user.click(office);
    await user.click(await screen.findByRole("option", { name: "Inherit" }));
    await waitFor(() => {
      expect(sent).toEqual([[OFFICE.id, { policy_id: null }]]);
    });
  });

  it("is assigned to the selected devices", async () => {
    const user = userEvent.setup();
    let sent: unknown;
    const devices = [device(1, "web-1"), device(2, "web-2")];
    respond("GET", "/api/v1/rmm/devices", 200, {
      items: devices,
      matching: 2,
      total: 2,
    });
    respondWith("POST", "/api/v1/rmm/devices/policy", (body) => {
      sent = body;
      return result(204);
    });
    renderApp("/devices");
    await user.click(await screen.findByRole("checkbox", { name: "Select web-2" }));
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Assign Policy" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Assign Policy" }));
    await user.click(dialog.getByRole("combobox", { name: "Policy" }));
    await user.click(await screen.findByRole("option", { name: "Servers" }));
    await user.click(dialog.getByRole("button", { name: "Assign" }));
    await waitFor(() => {
      expect(sent).toEqual({
        device_ids: [devices[1]?.id],
        policy_id: SERVERS.id,
      });
    });
  });
});

describe("a check in words", () => {
  const common = {
    id: "c",
    name: "C",
    severity: "warning",
    enabled: true,
  } as const;
  it("says when it fails", () => {
    expect(
      describeCheck({
        ...common,
        kind: "disk",
        free: 20,
        unit: "gigabytes",
        volumes: "named",
        names: ["D:", "/srv"],
      }),
    ).toBe("D:, /srv under 20 GB free");
    expect(
      describeCheck({
        ...common,
        kind: "service",
        windows: "Spooler",
        linux: null,
      }),
    ).toBe("Spooler (Windows) not running for 2 minutes");
    expect(
      describeCheck({
        ...common,
        kind: "offline",
        minutes: 1,
        devices: "servers",
      }),
    ).toBe("A server not connected for 1 minute");
  });
  it("gets an id of its own", () => {
    expect(newId()).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
  });
});
