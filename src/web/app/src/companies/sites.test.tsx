// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ADA, GRACE, company, renderApp, signIn } from "../test/render";

vi.mock("../api/client", () => import("../test/apiMock"));

const ACME = company("0192f0c4-0000-7000-8000-0000000000a1", "Acme Corp");
const PATH = `/companies/${String(ACME.short_id)}/sites`;
const OFFICE = {
  id: "0192f0c4-0000-7000-8000-0000000000b1",
  name: "Office",
  address_1: "1 Main St",
  address_2: "",
  city: "Springfield",
  region: "IL",
  postal_code: "62701",
  country: "US",
  is_primary: true,
  device_count: 3,
};

let sites: (typeof OFFICE)[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  sites = [OFFICE];
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respondWith("GET", "/api/v1/companies/{id}/sites", () => result(200, sites));
  respond("GET", "/api/v1/rmm/site-packages", 200, { items: [] });
});

describe("Sites", () => {
  it("lists a company's sites, and adds and changes one", async () => {
    const user = userEvent.setup();
    const saved: unknown[] = [];
    respondWith("POST", "/api/v1/companies/{id}/sites", (body) => {
      saved.push(body);
      sites = [
        OFFICE,
        { ...OFFICE, ...(body as object), id: "site-2", is_primary: false, device_count: 0 },
      ];
      return result(201, sites[1]);
    });
    respondWith("PUT", "/api/v1/companies/{id}/sites/{site_id}", (body, request) => {
      saved.push([request.params?.path, body]);
      return result(204);
    });
    renderApp(PATH);
    const table = within(await screen.findByRole("table", { name: "Sites" }));
    expect(table.getByText("1 Main St, Springfield, IL 62701, US")).toBeTruthy();
    expect(table.getByText("Primary")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "New Site" }));
    let dialog = within(await screen.findByRole("dialog", { name: "New Site" }));
    await user.click(dialog.getByRole("button", { name: "Create Site" }));
    expect(dialog.getByText("Enter a site name.")).toBeTruthy();
    expect(dialog.getByText("Enter an address.")).toBeTruthy();
    await user.type(dialog.getByLabelText(/^Site Name/), "Depot");
    await user.type(dialog.getByLabelText(/^Address \*|^Address$/), "2 Dock Rd");
    await user.click(dialog.getByRole("button", { name: "Create Site" }));
    expect(await table.findByText("Depot")).toBeTruthy();
    expect(saved[0]).toMatchObject({ name: "Depot", address_1: "2 Dock Rd", country: null });

    await user.click(table.getByRole("button", { name: "Edit Office" }));
    dialog = within(await screen.findByRole("dialog", { name: "Edit Site" }));
    await user.type(dialog.getByLabelText("City"), " East");
    await user.click(dialog.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(saved[1]).toEqual([
        { id: ACME.id, site_id: OFFICE.id },
        expect.objectContaining({ name: "Office", city: "Springfield East", country: "US" }),
      ]);
    });
  });

  it("says why a site with devices is not deleted", async () => {
    const user = userEvent.setup();
    respond("DELETE", "/api/v1/companies/{id}/sites/{site_id}", 409, {
      code: "site_has_devices",
      detail: "Move its devices to another site first.",
    });
    renderApp(PATH);
    await user.click(await screen.findByRole("button", { name: "Delete Office" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Delete Site" }));
    await user.click(dialog.getByRole("button", { name: "Delete Site" }));
    expect(await dialog.findByText("Move its devices to another site first.")).toBeTruthy();
  });

  it("only shows them to users who may not edit companies", async () => {
    signIn(GRACE);
    renderApp(PATH);
    await screen.findByRole("table", { name: "Sites" });
    expect(screen.queryByRole("button", { name: "New Site" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit Office" })).toBeNull();
  });
});
