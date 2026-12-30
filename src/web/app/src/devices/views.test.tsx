// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, device } from "../test/devices";
import { ADA, companyPage, renderApp, signIn } from "../test/render";
import { dayOf, dayStart } from "./conditions";
import { BUILT_IN, type DeviceTable, type OwnView } from "./views";

vi.mock("../api/client", () => import("../test/apiMock"));

const WEB = device(1, "web-1");
const GB = 2 ** 30;

const own = (id: string, name: string, over: Partial<OwnView> = {}): OwnView => ({
  ...BUILT_IN.general,
  id,
  name,
  starred: false,
  columns: ["memory", "groups", "company"],
  ...over,
});

let views: OwnView[];
let queries: Record<string, unknown>[];
let saved: [string, unknown][];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  views = [];
  queries = [];
  saved = [];
  respondWith("GET", "/api/v1/rmm/devices", (_body, request) => {
    queries.push(request.params?.query ?? {});
    const extra = {
      device_id: WEB.id,
      manufacturer: "Dell",
      model: "R650",
      serial_number: "",
      processor: "",
      memory_bytes: 16 * GB,
      ip_addresses: [],
      mac_addresses: [],
      storage_bytes: null,
      free_bytes: null,
      groups: [{ short_id: 700000001, name: "Front office" }],
    };
    return result(200, { items: [WEB], extras: [extra], matching: 1, total: 3 });
  });
  respond("GET", "/api/v1/rmm/groups", 200, { items: [] });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respondWith("GET", "/api/v1/rmm/device-views", () => result(200, { items: views }));
  respondWith("POST", "/api/v1/rmm/device-views", (body) => {
    const view = { ...(body as DeviceTable), id: `new-${String(views.length)}`, starred: false };
    saved.push(["new", body]);
    views = [...views, view];
    return result(201, view);
  });
  respondWith("PUT", "/api/v1/rmm/device-views/{id}", (body, request) => {
    const id = request.params?.path?.id ?? "";
    saved.push([id, body]);
    views = views.map((v) => (v.id === id ? { ...v, ...(body as DeviceTable) } : v));
    return result(200, views.find((v) => v.id === id));
  });
  respondWith("PUT", "/api/v1/rmm/device-views/{id}/star", (body, request) => {
    const id = request.params?.path?.id;
    views = views.map((v) => (v.id === id ? { ...v, ...(body as { starred: boolean }) } : v));
    return result(200, views.find((v) => v.id === id));
  });
  respondWith("DELETE", "/api/v1/rmm/device-views/{id}", (_body, request) => {
    views = views.filter((v) => v.id !== request.params?.path?.id);
    return result(204);
  });
});

async function open(path = "/devices") {
  const user = userEvent.setup();
  const app = renderApp(path);
  await screen.findByRole("table", { name: "Devices" });
  return { user, ...app };
}

const headers = () =>
  within(screen.getByRole("table", { name: "Devices" }))
    .getAllByRole("columnheader")
    .map((h) => h.getAttribute("aria-label") ?? h.textContent);
const tabs = () =>
  within(screen.getByRole("tablist", { name: "Views" }))
    .getAllByRole("tab")
    .map((t) => t.textContent);

describe("Views of devices", () => {
  it("are tabs once starred, and shown once without it", async () => {
    views = [
      own("a", "Laptops", { starred: true, rows_per_page: 25, sort: "memory", descending: true }),
      own("b", "Servers", {
        conditions: [{ column: "device_type", operator: "any_of", values: ["server"] }],
      }),
    ];
    const { user, router } = await open();
    await waitFor(() => {
      expect(tabs()).toEqual(["General", "Patching", "Laptops"]);
    });
    await user.click(screen.getByRole("tab", { name: "Laptops" }));
    await waitFor(() => {
      expect(headers()).toEqual(["Select", "Status", "Name", "Memory", "Groups", "Company"]);
    });
    expect(router.state.location.search).toEqual({ view: "a" });
    expect(queries.at(-1)).toMatchObject({
      sort: "memory",
      order: "desc",
      limit: 25,
      extras: true,
    });
    expect(queries.at(-1)?.view).toBeUndefined();
    expect(await screen.findByText("16.0 GB")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Front office" }).getAttribute("href")).toBe(
      "/groups/700000001",
    );

    // One that is no tab: named on the button while it is shown.
    await user.click(screen.getByRole("button", { name: "Views" }));
    await user.click(await screen.findByRole("button", { name: "Servers" }));
    const button = await screen.findByRole("button", { name: "Views: Servers" });
    expect(tabs()).toEqual(["General", "Patching", "Laptops"]);
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ view: "b", sort: "name" });
    });
    expect(screen.getByRole("group", { name: "Counts" }).textContent).toContain("Filtered 1");

    await user.click(button);
    await user.click(await screen.findByRole("button", { name: "Show Servers as a tab" }));
    await waitFor(() => {
      expect(tabs()).toEqual(["General", "Patching", "Laptops", "Servers"]);
    });
    await user.click(screen.getByRole("button", { name: "Show Laptops as a tab" }));
    await waitFor(() => {
      expect(tabs()).toEqual(["General", "Patching", "Servers"]);
    });
  });

  it("open from the address, or the one that opens first; an unknown one is General", async () => {
    views = [own("a", "Laptops", { opens_first: true })];
    const { router, unmount } = await open();
    expect(router.state.location.search).toEqual({ view: "a" });
    expect(queries).toHaveLength(1);
    unmount();
    const second = await open("/devices?view=patching");
    expect(headers()).toContain("Compliance");
    second.unmount();
    await open("/devices?view=somebody-elses");
    expect(headers()).toContain("Last Restart");
    expect(queries.at(-1)?.view).toBeUndefined();
  });

  it("leave the company out on a company's page", async () => {
    views = [own("a", "Laptops", { starred: true })];
    await open(`/companies/${String(ACME.short_id)}/agents?view=a`);
    expect(headers()).toEqual(["Select", "Status", "Name", "Memory", "Groups"]);
  });

  it("are made with columns in order and conditions, by keyboard alone", async () => {
    const { user } = await open();
    screen.getByRole("button", { name: "Views" }).focus();
    await user.keyboard("{Enter}");
    (await screen.findByRole("button", { name: "Add View" })).focus();
    await user.keyboard("{Enter}");
    const dialog = within(await screen.findByRole("dialog", { name: "Add View" }));
    const save = dialog.getByRole<HTMLButtonElement>("button", { name: "Save" });
    expect(save.disabled).toBe(true);
    await user.type(dialog.getByLabelText(/^Name/), "Big ones");
    await user.click(dialog.getByRole("checkbox", { name: "Open this view first" }));

    await user.click(dialog.getByRole("tab", { name: "Columns" }));
    const chosen = () =>
      within(dialog.getByRole("list", { name: "Chosen columns" }))
        .getAllByRole("listitem")
        .map((l) => l.textContent);
    expect(chosen()[0]).toBe("Friendly Name");
    await user.type(dialog.getByLabelText("Search columns"), "hardw");
    expect(dialog.queryByRole("checkbox", { name: "Site" })).toBeNull();
    await user.click(dialog.getByRole("checkbox", { name: "Memory" }));
    expect(chosen().at(-1)).toBe("Memory");
    dialog.getByRole("button", { name: "Move Memory up" }).focus();
    await user.keyboard("{Enter}");
    expect(chosen().at(-2)).toBe("Memory");
    await user.click(dialog.getByRole("button", { name: "Remove Remote" }));

    await user.click(dialog.getByRole("tab", { name: "Conditions" }));
    await user.click(dialog.getByRole("button", { name: "Add Condition" }));
    expect(save.disabled).toBe(true);
    const row = within(dialog.getByRole("group", { name: "Condition 1" }));
    await user.click(row.getByLabelText("Column", { selector: "input" }));
    await user.click(await screen.findByRole("option", { name: "Memory" }));
    await user.click(row.getByLabelText("Operator", { selector: "input" }));
    await user.click(await screen.findByRole("option", { name: ">" }));
    await user.type(row.getByLabelText("Value"), "8");
    expect(save.disabled).toBe(false);
    save.focus();
    await user.keyboard("{Enter}");

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(saved).toHaveLength(1);
    expect(saved[0]?.[1]).toMatchObject({
      name: "Big ones",
      opens_first: true,
      columns: [
        "friendly_name",
        "device_type",
        "company",
        "site",
        "last_user",
        "last_restart",
        "os",
        "memory",
        "alerts",
      ],
      conditions: [{ column: "memory", operator: "greater", values: ["8"] }],
    });
    // It is shown at once.
    expect(await screen.findByRole("button", { name: "Views: Big ones" })).toBeTruthy();
  });

  it("are changed, duplicated and deleted in their window", async () => {
    views = [own("a", "Laptops", { starred: true })];
    const { user } = await open("/devices?view=a");
    const edit = async () => {
      await user.click(screen.getByRole("button", { name: "Views" }));
      await user.click(await screen.findByRole("button", { name: "Edit Laptops" }));
      return within(await screen.findByRole("dialog", { name: "Edit View" }));
    };
    let dialog = await edit();
    await user.click(dialog.getByLabelText("Auto refresh", { selector: "input" }));
    await user.click(await screen.findByRole("option", { name: "1 minute" }));
    await user.click(dialog.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(saved.at(-1)).toMatchObject(["a", { refresh_seconds: 60, columns: views[0]?.columns }]);
    });
    expect(saved.at(-1)?.[1]).not.toHaveProperty("id");

    dialog = await edit();
    await user.click(dialog.getByRole("button", { name: "Duplicate" }));
    dialog = within(await screen.findByRole("dialog", { name: "Add View" }));
    expect(dialog.getByLabelText<HTMLInputElement>(/^Name/).value).toBe("Copy of Laptops");
    await user.click(dialog.getByRole("button", { name: "Cancel" }));

    // A default one is where many start from.
    await user.click(screen.getByRole("button", { name: "Views" }));
    expect(screen.queryByRole("button", { name: "Edit General" })).toBeNull();
    await user.click(await screen.findByRole("button", { name: "Duplicate Patching" }));
    dialog = within(await screen.findByRole("dialog", { name: "Add View" }));
    await user.click(dialog.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(saved.at(-1)?.[1]).toMatchObject({
        name: "Copy of Patching",
        columns: BUILT_IN.patching.columns,
      });
    });

    await user.click(await screen.findByRole("tab", { name: "Laptops" }));
    dialog = await edit();
    await user.click(dialog.getByRole("button", { name: "Delete" }));
    expect(views).toHaveLength(2);
    await user.click(dialog.getByRole("button", { name: "Delete This View" }));
    await waitFor(() => {
      expect(tabs()).toEqual(["General", "Patching"]);
    });
    expect(headers()).toContain("Last Restart");
  });

  it("take a day as it begins here", () => {
    expect(dayStart("2026-03-04")).toBe(new Date(2026, 2, 4).toISOString());
    expect(dayOf(dayStart("2026-03-04"))).toBe("2026-03-04");
    expect([dayStart(""), dayOf("")]).toEqual(["", ""]);
  });
});
