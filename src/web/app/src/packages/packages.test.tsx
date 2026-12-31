// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, DEPOT, OFFICE } from "../test/devices";
import { ADA, GRACE, renderApp, signIn } from "../test/render";
import type { PackageView, SitePackage } from "./queries";

vi.mock("../api/client", () => import("../test/apiMock"));

const ENDPOINT = {
  id: "0192f0c4-0000-7000-8000-0000000000f1",
  short_id: 300000001,
  name: "Usual",
};
const SERVERS = {
  id: "0192f0c4-0000-7000-8000-0000000000f2",
  short_id: 300000002,
  name: "Machine room",
};

function pack(n: number, name: string, over: Partial<PackageView> = {}): PackageView {
  return {
    id: `0192f0c4-0000-7000-8000-0000000000e${String(n)}`,
    short_id: 400000000 + n,
    name,
    description: "",
    endpoint_policy: null,
    desktop_policy: null,
    server_policy: null,
    communicator_policy: null,
    is_default: false,
    is_built_in: false,
    sites: 0,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    ...over,
  };
}

const DEFAULT = pack(1, "Default", {
  is_default: true,
  is_built_in: true,
  endpoint_policy: ENDPOINT,
  sites: 1,
});
const FULL = pack(2, "Full care", { server_policy: SERVERS, sites: 1 });

const at = (s: typeof OFFICE, p: PackageView): SitePackage => ({
  site_id: s.id,
  site_name: s.name,
  company_id: ACME.id,
  company_short_id: ACME.short_id,
  company_name: ACME.name,
  package: { id: p.id, short_id: p.short_id, name: p.name },
  is_default: p.is_default,
  devices: 3,
});

const assigned: unknown[] = [];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  assigned.length = 0;
  respond("GET", "/api/v1/rmm/packages", 200, { items: [DEFAULT, FULL] });
  respondWith("GET", "/api/v1/rmm/packages/{id}", (_body, request) => {
    const found = [DEFAULT, FULL].find((p) => String(p.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
  });
  respond("GET", "/api/v1/rmm/policies", 200, {
    items: [
      { ...ENDPOINT, kind: "endpoint", is_default: true, packages: [] },
      { ...SERVERS, kind: "server_updates", is_default: false, packages: [] },
    ],
  });
  respond("GET", "/api/v1/rmm/site-packages", 200, { items: [at(OFFICE, FULL), at(DEPOT, DEFAULT)] });
  respondWith("PUT", "/api/v1/rmm/site-packages", (body) => {
    assigned.push(body);
    return result(204);
  });
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [
    {
      id: OFFICE.id,
      name: OFFICE.name,
      address_1: "1 Main St",
      address_2: "",
      city: "Springfield",
      region: "IL",
      postal_code: "62701",
      country: "US",
      phone: "",
      is_primary: true,
      device_count: 0,
    },
  ]);
});

describe("Packages", () => {
  it("lists them with their policies, and adds one", async () => {
    const user = userEvent.setup();
    let sent: unknown;
    respondWith("POST", "/api/v1/rmm/packages", (body) => {
      sent = body;
      return result(201, FULL);
    });
    const { router } = renderApp("/policies/packages");
    const table = within(await screen.findByRole("table", { name: "Packages" }));
    const row = within(table.getByRole("link", { name: "Full care" }).closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent)).toEqual([
      "Full care",
      "The default",
      "None",
      "Machine room",
      "None",
      "1",
    ]);

    await user.click(screen.getByRole("button", { name: "Add" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Add Package" }));
    await user.type(dialog.getByLabelText("Name"), "New one");
    await user.click(dialog.getByRole("combobox", { name: "Server Updates Policy" }));
    // Only policies of the slot's kind are offered.
    expect(screen.queryByRole("option", { name: "Usual" })).toBeNull();
    await user.click(await screen.findByRole("option", { name: "Machine room" }));
    await user.click(dialog.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/policies/packages/${String(FULL.short_id)}`);
    });
    expect(sent).toEqual({
      name: "New one",
      description: "",
      endpoint_policy_id: null,
      desktop_policy_id: null,
      server_policy_id: SERVERS.id,
      communicator_policy_id: null,
    });
  });

  it("assigns sites, and has them use the default again", async () => {
    const user = userEvent.setup();
    renderApp(`/packages/${String(FULL.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Sites" }));
    const table = within(await screen.findByRole("table", { name: "Sites" }));
    expect(table.getByText("Office")).toBeTruthy();
    expect(table.queryByText("Depot")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Assign Sites" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Assign Sites" }));
    expect(dialog.queryByRole("checkbox", { name: "Office" })).toBeNull();
    // The company stands for all its sites.
    await user.click(dialog.getByRole("checkbox", { name: ACME.name }));
    await user.click(dialog.getByRole("button", { name: "Assign" }));
    await waitFor(() => {
      expect(assigned).toEqual([{ site_ids: [DEPOT.id], package_id: FULL.id }]);
    });

    await user.click(table.getByRole("checkbox", { name: "Select Office" }));
    await user.click(screen.getByRole("button", { name: "Use Default" }));
    await waitFor(() => {
      expect(assigned[1]).toEqual({ site_ids: [OFFICE.id], package_id: null });
    });
  });

  it("offers neither deleting the built-in one nor changing any without every company", async () => {
    const { unmount } = renderApp(`/packages/${String(DEFAULT.short_id)}`);
    await screen.findByRole("button", { name: "Save" });
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    unmount();
    signIn({ ...GRACE, role: "manager", all_companies: false });
    renderApp(`/packages/${String(FULL.short_id)}`);
    await screen.findByRole("tab", { name: "Sites" });
    for (const name of ["Save", "Delete", "Make Default"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
  });

  it("moved, and its old addresses lead to the new ones", async () => {
    const { router, unmount } = renderApp("/packages");
    await screen.findByRole("table", { name: "Packages" });
    expect(router.state.location.pathname).toBe("/policies/packages");
    expect(screen.getByRole("tab", { name: "Packages", selected: true })).toBeTruthy();
    expect(document.title).toBe("Policies & Packages — Outpost");
    unmount();
    const old = renderApp(`/packages/${String(FULL.short_id)}`);
    await screen.findByRole("heading", { level: 1, name: "Full care" });
    expect(old.router.state.location.pathname).toBe(`/policies/packages/${String(FULL.short_id)}`);
    const crumbs = within(screen.getByRole("navigation", { name: "Breadcrumb" }));
    expect(crumbs.getAllByRole("link").map((a) => a.textContent)).toEqual([
      "Policies & Packages",
      "Packages",
      "Full care",
    ]);
  });
});

describe("Assignments", () => {
  async function open() {
    const user = userEvent.setup();
    const app = renderApp("/policies/assignments");
    const table = within(await screen.findByRole("table", { name: "Assignments" }));
    return { user, table, ...app };
  }

  it("has a tab, and a row for each site", async () => {
    const user = userEvent.setup();
    const { router } = renderApp("/policies/packages");
    await user.click(await screen.findByRole("tab", { name: "Assignments" }));
    const table = within(await screen.findByRole("table", { name: "Assignments" }));
    expect(router.state.location.pathname).toBe("/policies/assignments");
    expect(
      table.getAllByRole("columnheader").map((h) => h.getAttribute("aria-label") ?? h.textContent),
    ).toEqual(["Select", "Company", "Site", "Devices", "Package"]);
    const row = within(table.getByText("Office").closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent).slice(1, 4)).toEqual([
      ACME.name,
      "Office",
      "3",
    ]);
  });

  it("changes one site's package in its row", async () => {
    const { user, table } = await open();
    const office = table.getByRole<HTMLInputElement>("combobox", {
      name: `Package of Office of ${ACME.name}`,
    });
    expect(office.value).toBe("Full care");
    await user.click(office);
    await user.click(await screen.findByRole("option", { name: "The default (Default)" }));
    await waitFor(() => {
      expect(assigned).toEqual([{ site_ids: [OFFICE.id], package_id: null }]);
    });
  });

  it("gives several sites a package, and takes it from them", async () => {
    const { user, table } = await open();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Assign Package" }).disabled).toBe(
      true,
    );
    await user.click(table.getByRole("checkbox", { name: "Select all shown" }));
    await user.click(screen.getByRole("button", { name: "Assign Package" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Assign Package" }));
    await user.click(dialog.getByRole("combobox", { name: "Package" }));
    await user.click(await screen.findByRole("option", { name: "Full care" }));
    await user.click(dialog.getByRole("button", { name: "Assign" }));
    await waitFor(() => {
      expect(assigned).toEqual([{ site_ids: [OFFICE.id, DEPOT.id], package_id: FULL.id }]);
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    await user.click(table.getByRole("checkbox", { name: /^Select Office/ }));
    await user.click(screen.getByRole("button", { name: "Remove Package" }));
    await waitFor(() => {
      expect(assigned[1]).toEqual({ site_ids: [OFFICE.id], package_id: null });
    });
  });

  it("filters, and acts only on what is shown", async () => {
    const { user, table } = await open();
    await user.click(table.getByRole("checkbox", { name: "Select all shown" }));
    await user.click(screen.getByRole("checkbox", { name: "Without a package" }));
    expect(table.queryByText("Office")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Remove Package" }));
    await waitFor(() => {
      expect(assigned).toEqual([{ site_ids: [DEPOT.id], package_id: null }]);
    });
    await user.click(screen.getByRole("checkbox", { name: "Without a package" }));
    await user.type(screen.getByRole("textbox", { name: "Search sites" }), "off");
    expect(table.queryByText("Depot")).toBeNull();
    expect(table.getByText("Office")).toBeTruthy();
    await user.clear(screen.getByRole("textbox", { name: "Search sites" }));
    await user.click(screen.getByRole("combobox", { name: "Company" }));
    expect(await screen.findByRole("option", { name: ACME.name })).toBeTruthy();
  });

  it("only shows packages to those who may not assign them", async () => {
    signIn(GRACE);
    const { table } = await open();
    expect(screen.queryByRole("button", { name: "Assign Package" })).toBeNull();
    expect(table.queryByRole("combobox")).toBeNull();
    expect(table.getByRole("link", { name: "Full care" }).getAttribute("href")).toBe(
      `/policies/packages/${String(FULL.short_id)}`,
    );
  });

  it("is where a company's page no longer is", async () => {
    const user = userEvent.setup();
    renderApp(`/companies/${String(ACME.short_id)}/sites`);
    const table = within(await screen.findByRole("table", { name: "Sites" }));
    expect(table.queryByRole("columnheader", { name: /Package/ })).toBeNull();
    // A site's own details still say it.
    await user.click(table.getByRole("button", { name: "Edit Office" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Edit Site" }));
    expect((await dialog.findByRole("link", { name: "Full care" })).getAttribute("href")).toBe(
      `/policies/packages/${String(FULL.short_id)}`,
    );
  });
});
