// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result, type MockRequest } from "../test/apiMock";
import { ADA, GRACE, company, renderApp, signIn } from "../test/render";

vi.mock("../api/client", () => import("../test/apiMock"));

const ACME = company("0192f0c4-0000-7000-8000-0000000000a1", "Acme Corp", {
  description: "Widgets",
  site_count: 2,
  device_count: 14,
  updated_at: "2026-02-03T04:05:06Z",
  primary_site: {
    name: "Head Office",
    address_1: "1 Main St",
    address_2: "",
    city: "Springfield",
    region: "IL",
    postal_code: "62701",
    country: "US",
  },
});
const GLOBEX = company("0192f0c4-0000-7000-8000-0000000000a2", "Globex");

const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

let items: ReturnType<typeof company>[];
let queries: Record<string, unknown>[];

beforeEach(() => {
  resetApi();
  items = [ACME, GLOBEX];
  queries = [];
  respondWith("GET", "/api/v1/companies", (_body, request: MockRequest) => {
    queries.push(request.params?.query ?? {});
    return result(200, { items, matching: items.length, total: 2 });
  });
});

describe("Companies", () => {
  it("lists the companies in a table, with a count", async () => {
    signIn(ADA);
    renderApp("/companies");
    const table = within(await screen.findByRole("table", { name: "Companies" }));
    const row = within(table.getByRole("link", { name: "Acme Corp" }).closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent).slice(1, 6)).toEqual([
      "Acme Corp",
      "2",
      "14",
      DATE.format(new Date("2026-01-01T00:00:00Z")),
      DATE.format(new Date("2026-02-03T04:05:06Z")),
    ]);
    expect(screen.getByText("2 of 2")).toBeTruthy();
    expect(screen.queryByText("Recents")).toBeNull();
    expect(screen.queryByText("Favorites")).toBeNull();
    expect(document.title).toBe("Companies — Outpost");
  });

  it("sorts on the server and searches", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    renderApp("/companies");
    const table = within(await screen.findByRole("table", { name: "Companies" }));
    const name = table.getByRole("button", { name: "Name" });
    expect(name.closest("th")?.getAttribute("aria-sort")).toBe("ascending");
    await user.click(name);
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ sort: "name", order: "desc" });
    });
    await user.click(table.getByRole("button", { name: "Agents" }));
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ sort: "devices", order: "asc" });
    });
    await user.click(table.getByRole("button", { name: "Updated On" }));
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ sort: "updated_at", order: "asc" });
    });

    await user.type(screen.getByLabelText("Search companies"), "glob");
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ q: "glob", offset: 0 });
    });
  });

  it("archives the selected companies after asking", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    const archived: string[] = [];
    respondWith("POST", "/api/v1/companies/{id}/archive", (_body, request) => {
      const id = request.params?.path?.id ?? "";
      archived.push(id);
      items = items.filter((o) => o.id !== id);
      return result(200, {});
    });
    renderApp("/companies");
    await user.click(await screen.findByRole("checkbox", { name: "Select all on this page" }));
    expect(screen.getByText("2 selected")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Archive" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Archive 2 Companies" }));
    await user.click(dialog.getByRole("button", { name: "Archive 2 Companies" }));
    await waitFor(() => {
      expect(archived).toEqual([ACME.id, GLOBEX.id]);
    });
  });

  it("hides New, Edit and Archive from read-only users", async () => {
    signIn(GRACE);
    renderApp("/companies");
    const table = within(await screen.findByRole("table", { name: "Companies" }));
    expect(screen.queryByRole("link", { name: "New" })).toBeNull();
    expect(table.queryByRole("link", { name: "Edit Acme Corp" })).toBeNull();
    expect(table.queryByRole("button", { name: "Archive Acme Corp" })).toBeNull();
  });

  it("creates a company with its primary site", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    let sent: unknown;
    respondWith("POST", "/api/v1/companies", (body) => {
      sent = body;
      return result(201, { ...company("0192f0c4-0000-7000-8000-0000000000a3", "Initech"), primary_site: null });
    });
    renderApp("/companies/new");
    expect(await screen.findByRole("heading", { level: 1, name: "New Company" })).toBeTruthy();
    await user.type(await screen.findByRole("textbox", { name: "Name" }), "Initech");
    await user.type(screen.getByRole("textbox", { name: "Site Name" }), "Head office");
    await user.type(screen.getByRole("textbox", { name: "Address" }), "1 Main St");
    await user.click(screen.getByRole("button", { name: "Create Company" }));
    await waitFor(() => {
      expect(sent).toBeDefined();
    });
    expect(sent).toEqual({
      name: "Initech",
      description: "",
      primary_site: {
        name: "Head office",
        address_1: "1 Main St",
        address_2: "",
        city: "",
        region: "",
        postal_code: "",
        country: null,
      },
    });
    expect(await screen.findByRole("heading", { level: 1, name: "Companies" })).toBeTruthy();
  });

  it("asks for a name and a primary site", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    renderApp("/companies/new");
    await user.click(await screen.findByRole("button", { name: "Create Company" }));
    expect(await screen.findByText("Enter a name.")).toBeTruthy();
    expect(screen.getByText("Enter a site name.")).toBeTruthy();
    expect(screen.getByText("Enter an address.")).toBeTruthy();
  });

  it("keeps people without access to every company from creating one", async () => {
    signIn({ ...GRACE, role: "technician", all_companies: false });
    renderApp("/companies/new");
    expect(await screen.findByText(/not authorized/i)).toBeTruthy();
  });

  it("opens a company on Info, with a tab each for its sites and agents", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    respond("GET", "/api/v1/companies/{id}", 200, ACME);
    respond("GET", "/api/v1/companies/{id}/sites", 200, []);
    respond("GET", "/api/v1/rmm/site-packages", 200, { items: [] });
    respond("GET", "/api/v1/rmm/groups", 200, { items: [] });
    respond("GET", "/api/v1/rmm/devices", 200, { items: [], matching: 0, total: 0 });
    const { router } = renderApp("/companies");
    const table = within(await screen.findByRole("table", { name: "Companies" }));
    await user.click(table.getByRole("link", { name: "Acme Corp" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Acme Corp" })).toBeTruthy();
    const home = `/companies/${String(ACME.short_id)}`;
    expect(router.state.location.pathname).toBe(home);
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "Info",
      "Sites",
      "Agents",
    ]);
    expect(screen.getByRole("tab", { name: "Info", selected: true })).toBeTruthy();
    expect(screen.getByText("Widgets")).toBeTruthy();
    expect(screen.getByText(/1 Main St\s+Springfield, IL 62701/)).toBeTruthy();
    expect(screen.getByRole("link", { name: "Edit" }).getAttribute("href")).toBe(`${home}/edit`);
    const crumbs = () =>
      within(screen.getByRole("navigation", { name: "Breadcrumb" }))
        .getAllByRole("link")
        .map((a) => a.textContent);
    expect(crumbs()).toEqual(["Companies", "Acme Corp", "Info"]);

    await user.click(screen.getByRole("tab", { name: "Sites" }));
    expect(await screen.findByText(/No sites yet/)).toBeTruthy();
    expect(router.state.location.pathname).toBe(`${home}/sites`);
    expect(document.title).toBe("Sites — Acme Corp — Outpost");
    expect(screen.getByRole("tab", { name: "Sites", selected: true })).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Agents" }));
    expect(await screen.findByRole("heading", { level: 2, name: "Agents" })).toBeTruthy();
    expect(router.state.location.pathname).toBe(`${home}/agents`);
    expect(screen.getByRole("tab", { name: "Agents", selected: true })).toBeTruthy();
    expect(crumbs()).toEqual(["Companies", "Acme Corp", "Agents"]);
  });

  it("changes a company on a page without the tabs", async () => {
    signIn(ADA);
    const user = userEvent.setup();
    let sent: unknown;
    respond("GET", "/api/v1/companies/{id}", 200, ACME);
    respondWith("PATCH", "/api/v1/companies/{id}", (body) => {
      sent = body;
      return result(200, ACME);
    });
    renderApp(`/companies/${String(ACME.short_id)}/edit`);
    const description = await screen.findByRole("textbox", { name: "Description" });
    expect(screen.queryByRole("tab")).toBeNull();
    await user.clear(description);
    await user.type(description, "Gadgets");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(sent).toMatchObject({ name: "Acme Corp", description: "Gadgets" });
    });
    expect(await screen.findByRole("tab", { name: "Info" })).toBeTruthy();
  });

  it("says so when the company does not exist", async () => {
    signIn(ADA);
    respond("GET", "/api/v1/companies/{id}", 404, {
      type: "about:blank",
      title: "Not Found",
      status: 404,
      code: "not_found",
      detail: "No such company.",
    });
    renderApp("/companies/999999999");
    expect(await screen.findByText(/There is no such company/)).toBeTruthy();
  });
});
