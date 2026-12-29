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
    const { router } = renderApp("/packages");
    const table = within(await screen.findByRole("table", { name: "Packages" }));
    const row = within(table.getByRole("link", { name: "Full care" }).closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent)).toEqual([
      "Full care",
      "The default",
      "None",
      "Machine room",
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
      expect(router.state.location.pathname).toBe(`/packages/${String(FULL.short_id)}`);
    });
    expect(sent).toEqual({
      name: "New one",
      description: "",
      endpoint_policy_id: null,
      desktop_policy_id: null,
      server_policy_id: SERVERS.id,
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

  it("shows and changes the package of a company's sites", async () => {
    const user = userEvent.setup();
    renderApp(`/companies/${String(ACME.short_id)}/sites`);
    const office = await screen.findByRole<HTMLInputElement>("combobox", {
      name: "Package of Office",
    });
    expect(office.value).toBe("Full care");
    await user.click(office);
    await user.click(await screen.findByRole("option", { name: "The default (Default)" }));
    await waitFor(() => {
      expect(assigned).toEqual([{ site_ids: [OFFICE.id], package_id: null }]);
    });
  });
});
