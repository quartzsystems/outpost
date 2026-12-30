// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, DEPOT, device, OFFICE, site, type Device } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, GRACE, companyPage, renderApp, signIn } from "../test/render";
import type { DeviceSuggestions } from "./search";

// Its charts and terminal take long to load on a busy machine; the tests wait
// for what the page does, not for that.
beforeAll(async () => {
  await import("./DevicePage");
}, 60_000);

vi.mock("../api/client", () => import("../test/apiMock"));

const FRONT = device(1, "FRONT-DESK", { friendly_name: "Front desk" });
const WEB = device(2, "web-1", {
  os_family: "linux",
  os_name: "Debian GNU/Linux",
  os_version: "12",
  device_type: "server",
  is_virtual: true,
  last_user: null,
});

let queries: Record<string, unknown>[];
let devices: Device[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  queries = [];
  devices = [FRONT, WEB];
  respondWith("GET", "/api/v1/rmm/devices", (_body, request) => {
    const query = request.params?.query ?? {};
    queries.push(query);
    const q = query.q as string | undefined;
    const items = devices.filter(
      (d) => q === undefined || d.name.toLowerCase().includes(q.toLowerCase()),
    );
    return result(200, { items, extras: [], matching: items.length, total: devices.length });
  });
  respondWith("GET", "/api/v1/rmm/devices/{id}", (_body, request) => {
    const found = devices.find((d) => String(d.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
  });
  respond("GET", "/api/v1/rmm/device-search", 200, { groups: [] });
  respond("GET", "/api/v1/rmm/groups", 200, { items: [] });
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, {
    items: [{ id: "g", short_id: 700000001, name: "Front office", kind: "static" }],
  });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE), site(DEPOT)]);
});

async function openDevices(path = "/devices") {
  const user = userEvent.setup();
  const app = renderApp(path);
  const table = within(await screen.findByRole("table", { name: "Devices" }));
  return { user, table, ...app };
}

const counts = () => screen.getByRole("group", { name: "Counts" }).textContent;

describe("Devices", () => {
  it("shows the columns in order, and each device's facts", async () => {
    const { table } = await openDevices();
    expect(
      table.getAllByRole("columnheader").map((h) => h.getAttribute("aria-label") ?? h.textContent),
    ).toEqual([
      "Select",
      "Status",
      "Name",
      "Friendly Name",
      "Remote",
      "Device Type",
      "Company",
      "Site",
      "Last User",
      "Last Restart",
      "OS",
      "Alerts",
    ]);
    const row = within(table.getByRole("link", { name: "web-1" }).closest("tr") as HTMLElement);
    expect(row.getByText("Server (Virtual)")).toBeTruthy();
    expect(row.getByText("Debian GNU/Linux 12")).toBeTruthy();
    expect(row.getByText("—")).toBeTruthy();
    expect(row.getByRole("link", { name: "Acme Corp" }).getAttribute("href")).toBe(
      `/companies/${String(ACME.short_id)}`,
    );
    expect(row.getByRole("img", { name: /^Offline, last seen / })).toBeTruthy();
    expect(table.getByRole("link", { name: "FRONT-DESK" }).getAttribute("href")).toBe(
      `/devices/${String(FRONT.short_id)}`,
    );
  });

  it("counts the devices, those a search matches, and those selected", async () => {
    const { user, table } = await openDevices();
    expect(counts()).toBe("Total 2Filtered 0Selected 0");
    await user.click(table.getByRole("checkbox", { name: "Select all shown" }));
    expect(counts()).toBe("Total 2Filtered 0Selected 2");
    await user.click(table.getByRole("checkbox", { name: "Select web-1" }));
    expect(counts()).toBe("Total 2Filtered 0Selected 1");

    await user.type(screen.getByLabelText("Search devices"), "web{Enter}");
    await waitFor(() => {
      expect(counts()).toBe("Total 2Filtered 1Selected 0");
    });
    expect(queries.at(-1)).toMatchObject({ q: "web", sort: "name", order: "asc", offset: 0 });
    await user.click(table.getByRole("button", { name: "Last Restart" }));
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ sort: "last_restart", order: "asc" });
    });
  });

  it("suggests what a text could mean, and filters by it or opens the device", async () => {
    const asked: unknown[] = [];
    const none = { of: null, id: null, device_short_id: null, devices: null };
    respondWith("GET", "/api/v1/rmm/device-search", (_body, request) => {
      asked.push(request.params?.query);
      const groups: DeviceSuggestions[] = [
        {
          field: "company",
          total: 1,
          items: [{ ...none, text: "Acme Corp", id: ACME.id, devices: 2 }],
        },
        {
          field: "last_user",
          total: 7,
          items: [{ ...none, text: "grace", devices: 1 }],
        },
        {
          field: "serial_number",
          total: 1,
          items: [{ ...none, text: "SN-AC-1", of: "web-1", device_short_id: WEB.short_id }],
        },
      ];
      return result(200, { groups });
    });
    const { user, table, router } = await openDevices();
    const box = screen.getByLabelText("Search devices");
    await user.type(box, "a");
    await user.type(box, "c");
    const options = await screen.findAllByRole("option");
    expect(asked).toEqual([{ q: "ac" }]);
    expect(options.map((o) => o.textContent)).toEqual([
      "Acme Corp2 devices",
      "grace1 device",
      "View all 7 matches",
      "SN-AC-1 · web-1",
    ]);
    // The part that matches is in bold.
    expect(within(options[0] as HTMLElement).getByText("Ac")).toBeTruthy();
    for (const heading of ["Company", "Last User", "Serial Number"]) {
      expect(screen.getAllByText(heading).length).toBeGreaterThan(0);
    }
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("option")).toBeNull();
    });

    await user.type(box, "m");
    await screen.findAllByRole("option");
    await user.keyboard("{ArrowDown}{Enter}");
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ in_company: ACME.id });
    });
    expect(router.state.location.search).toEqual({ company: ACME.id });
    expect(counts()).toBe("Total 2Filtered 2Selected 0");

    await user.type(box, "ac");
    await user.click(await screen.findByRole("option", { name: "View all 7 matches" }));
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({
        in_company: ACME.id,
        found_in: "last_user",
        found: "ac",
      });
    });
    await user.click(screen.getByRole("button", { name: "Remove Company: Acme Corp" }));
    await waitFor(() => {
      expect(router.state.location.search).toEqual({ in: "last_user", found: "ac" });
    });
    expect(table.getAllByRole("row")).toHaveLength(3);

    await user.type(box, "ac");
    const last = (await screen.findAllByRole("option")).at(-1) as HTMLElement;
    expect(last.textContent).toBe("SN-AC-1 · web-1");
    await user.click(last);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/devices/${String(WEB.short_id)}`);
    });
  });

  it("opens with the filters of the address", async () => {
    await openDevices("/devices?user=grace&q=web");
    expect(queries.at(-1)).toMatchObject({ q: "web", last_user: "grace" });
    const chips = within(screen.getByRole("group", { name: "Filters set" }));
    expect(chips.getByText("Last User: grace")).toBeTruthy();
    expect(chips.getByText("Search: web")).toBeTruthy();
  });

  it("offers Run, Manage and the filters, and says why there is no terminal", async () => {
    const { user, table } = await openDevices();
    expect(screen.getByRole("button", { name: "Filters" })).toBeTruthy();
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["General", "Patching"]);
    // Membership of a group is managed on the group's own page.
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await screen.findByRole("menuitem", { name: "Download Agent" });
    expect(screen.queryByRole("menuitem", { name: /Group/ })).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("menu")).toBeNull();
    });
    await user.click(screen.getByRole("button", { name: "Run" }));
    // For the selected devices, of which there are none.
    const task = await screen.findByRole<HTMLButtonElement>("menuitem", { name: "Task" });
    expect(task.disabled).toBe(true);
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("menu")).toBeNull();
    });

    await user.click(table.getByRole("button", { name: "Remote for web-1" }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["Terminal", "Remote Desktop"]);
    for (const item of items) expect((item as HTMLButtonElement).disabled).toBe(true);
    await user.hover(items[0]?.parentElement as HTMLElement);
    expect(await screen.findByText("The device is offline")).toBeTruthy();
  });

  it("leaves managing out for users who may not", async () => {
    signIn(GRACE);
    const { table } = await openDevices();
    expect(screen.queryByRole("button", { name: "Run" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Manage" })).toBeNull();
    expect(table.queryByRole("button", { name: /Edit friendly name/ })).toBeNull();
    expect(table.getByText("Front desk")).toBeTruthy();
  });

  it("edits a friendly name in place", async () => {
    const sent: unknown[] = [];
    respondWith("PATCH", "/api/v1/rmm/devices/{id}", (body, request) => {
      sent.push([request.params?.path?.id, body]);
      return result(200, { ...FRONT, ...(body as object) });
    });
    const { user, table } = await openDevices();
    const edit = () => table.getByRole("button", { name: "Edit friendly name of FRONT-DESK" });

    // The name itself is only text.
    await user.click(table.getByText("Front desk"));
    expect(table.queryByLabelText("Friendly name of FRONT-DESK")).toBeNull();
    edit().focus();
    await user.keyboard("{Enter}");
    await user.type(table.getByLabelText("Friendly name of FRONT-DESK"), "nothing{Escape}");
    expect(sent).toEqual([]);
    expect(document.activeElement).toBe(edit());

    await user.click(edit());
    const field = table.getByLabelText("Friendly name of FRONT-DESK");
    await user.clear(field);
    await user.type(field, "  Reception {Enter}");
    expect(await table.findByText("Reception")).toBeTruthy();
    expect(sent).toEqual([[FRONT.id, { friendly_name: "Reception" }]]);
  });

  it("follows the event stream: status, changes, and devices that come and go", async () => {
    const { table, unmount } = await openDevices();
    const status = { type: "status", device_id: WEB.id, agent: "rmm" } as const;
    expect(sendEvent({ ...status, online: true, last_seen_at: "2026-03-05T00:00:00Z" })).toBe(1);
    expect(await table.findAllByRole("img", { name: "Online" })).toHaveLength(1);
    sendEvent({ ...status, online: false, last_seen_at: "2026-03-05T00:00:00Z" });
    await waitFor(() => {
      expect(table.queryByRole("img", { name: "Online" })).toBeNull();
    });

    sendEvent({ type: "updated", device: { ...WEB, last_user: "root" } });
    expect(await table.findByText("root")).toBeTruthy();

    // One no list shows: the list is loaded again.
    const added = device(3, "new-1");
    devices = [FRONT, added];
    sendEvent({ type: "updated", device: added });
    expect(await table.findByRole("link", { name: "new-1" })).toBeTruthy();
    expect(table.queryByRole("link", { name: "web-1" })).toBeNull();

    devices = [added];
    sendEvent({ type: "reset" });
    await waitFor(() => {
      expect(table.queryByRole("link", { name: "FRONT-DESK" })).toBeNull();
    });
    unmount();
    expect(sendEvent({ type: "reset" })).toBe(0);
  });

  it("shows a company's own devices, without the company", async () => {
    const { table } = await openDevices(`/companies/${String(ACME.short_id)}/agents`);
    expect(screen.getByRole("heading", { level: 2, name: "Agents" })).toBeTruthy();
    expect(table.queryByRole("columnheader", { name: /Company/ })).toBeNull();
    expect(queries.at(-1)).toMatchObject({ company_id: ACME.id });
  });
});

describe("a device's page", () => {
  it("shows every fact, moves it to another site and archives it", async () => {
    const user = userEvent.setup();
    const moved: unknown[] = [];
    respondWith("PATCH", "/api/v1/rmm/devices/{id}", (body) => {
      moved.push(body);
      return result(200, { ...FRONT, site: DEPOT });
    });
    let archived: string | undefined;
    respondWith("POST", "/api/v1/rmm/devices/{id}/archive", (_body, request) => {
      archived = request.params?.path?.id;
      devices = [WEB];
      return result(200, FRONT);
    });
    const { router } = renderApp(`/devices/${String(FRONT.short_id)}`);
    expect(await screen.findByRole("heading", { level: 1, name: "FRONT-DESK" })).toBeTruthy();
    expect(document.title).toBe("FRONT-DESK — Outpost");
    const crumbs = within(screen.getByRole("navigation", { name: "Breadcrumb" }));
    expect(crumbs.getAllByRole("link").map((a) => a.textContent)).toEqual([
      "Devices",
      "FRONT-DESK",
    ]);
    const facts = within(screen.getByRole("region", { name: "Device" }));
    for (const text of ["Desktop", "Windows 11 Pro 10.0.26100", "grace"]) {
      expect(facts.getByText(text)).toBeTruthy();
    }
    expect(
      within(screen.getByRole("region", { name: "Outpost Agent" })).getByText("0.2.0"),
    ).toBeTruthy();
    expect(
      within(screen.getByRole("region", { name: "Outpost Remote Agent" })).getByText(
        "Offline, never seen",
      ),
    ).toBeTruthy();

    // Nothing was reported of these yet.
    for (const part of ["Hardware", "Network Addresses", "Storage"]) {
      expect(within(screen.getByRole("region", { name: part })).getAllByText("—")).toBeTruthy();
    }
    expect(screen.queryByRole("region", { name: "Package and Policies" })).toBeNull();
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "Overview",
      "Inventory",
      "Software",
      "Alerts",
      "Patching",
      "Tasks",
      "Remote Sessions",
      "Settings",
    ]);

    const place = within(screen.getByRole("region", { name: "Company, Site and Groups" }));
    expect((await place.findByRole("link", { name: "Front office" })).getAttribute("href")).toBe(
      "/groups/700000001",
    );

    await user.click(screen.getByRole("combobox", { name: "Site" }));
    await user.click(await screen.findByRole("option", { name: "Depot" }));
    await waitFor(() => {
      expect(screen.getByRole<HTMLInputElement>("combobox", { name: "Site" }).value).toBe("Depot");
    });
    expect(moved).toEqual([{ site_id: DEPOT.id }]);

    await user.click(screen.getByRole("button", { name: "Archive" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Archive Device" }));
    await user.click(dialog.getByRole("button", { name: "Archive" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/devices");
    });
    expect(archived).toBe(FRONT.id);
  });

  it("says when there is no such device", async () => {
    renderApp("/devices/999999999");
    expect(await screen.findByText(/There is no such device/)).toBeTruthy();
  });
});

describe("Uninstall Agent", () => {
  const PENDING = {
    state: "pending" as const,
    ordered_at: "2026-03-02T00:00:00Z",
    user_name: "Ada",
    reason: null,
  };

  it("asks, orders it for the selected devices, and takes it back", async () => {
    const asked: unknown[] = [];
    respondWith("POST", "/api/v1/rmm/devices/uninstall", (body) => {
      asked.push(["order", body]);
      return result(200, { devices: 1 });
    });
    respondWith("POST", "/api/v1/rmm/devices/uninstall/cancel", (body) => {
      asked.push(["cancel", body]);
      return result(200, { devices: 1 });
    });
    devices = [{ ...FRONT, uninstall: PENDING }];
    const { user, table } = await openDevices();
    expect(table.getByText("Uninstall pending")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Manage" }));
    const none = await screen.findByRole<HTMLButtonElement>("menuitem", { name: "Uninstall Agent" });
    expect(none.disabled).toBe(true);
    await user.keyboard("{Escape}");
    await user.click(table.getByRole("checkbox", { name: `Select ${FRONT.name}` }));
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Uninstall Agent" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Uninstall Agent" }));
    expect(dialog.getByText(FRONT.friendly_name)).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Uninstall" }));
    await waitFor(() => {
      expect(asked).toEqual([["order", { device_ids: [FRONT.id] }]]);
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Cancel Uninstall" }));
    await waitFor(() => {
      expect(asked[1]).toEqual(["cancel", { device_ids: [FRONT.id] }]);
    });
  });

  it("says on the device's page why it failed", async () => {
    let dismissed: unknown;
    const failed = { ...PENDING, state: "failed" as const, reason: "it does not run" };
    devices = [{ ...FRONT, uninstall: failed }];
    respondWith("POST", "/api/v1/rmm/devices/uninstall/cancel", (body) => {
      dismissed = body;
      return result(200, { devices: 1 });
    });
    const user = userEvent.setup();
    renderApp(`/devices/${String(FRONT.short_id)}`);
    expect(await screen.findByText(/could not be removed: it does not run/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Uninstall Agent" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    await waitFor(() => {
      expect(dismissed).toEqual({ device_ids: [FRONT.id] });
    });
  });
});

describe("Download Agent", () => {
  let created: Record<string, unknown>[];
  let revoked: [string | undefined, unknown][];

  beforeEach(() => {
    created = [];
    revoked = [];
    respondWith("POST", "/api/v1/rmm/enrollment-tokens", (body) => {
      created.push(body as Record<string, unknown>);
      const n = created.length;
      return result(201, {
        token: { id: `token-${String(n)}` },
        installers: (["windows", "macos", "linux"] as const).map((system) => ({
          system,
          download_url: `https://outpost.example.com/download/${system}/${String(n)}`,
          command: `install ${system} ${String(n)}`,
        })),
      });
    });
    respondWith("DELETE", "/api/v1/rmm/enrollment-tokens/{id}", (_body, request) => {
      revoked.push([request.params?.path?.id, request.params?.query]);
      return result(204);
    });
  });

  async function openDialog() {
    const { user } = await openDevices();
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByRole("menuitem", { name: "Download Agent" }));
    return { user, dialog: within(await screen.findByRole("dialog", { name: "Download Agent" })) };
  }

  it("makes a token once a site is chosen, and another when anything changes", async () => {
    const { user, dialog } = await openDialog();
    expect(created).toEqual([]);
    await user.click(dialog.getByRole("combobox", { name: "Company" }));
    await user.click(await screen.findByRole("option", { name: "Acme Corp" }));
    await waitFor(() => {
      expect(dialog.getByRole<HTMLInputElement>("combobox", { name: "Site" }).disabled).toBe(false);
    });
    expect(created).toEqual([]);
    await user.click(dialog.getByRole("combobox", { name: "Site" }));
    await user.click(await screen.findByRole("option", { name: "Office" }));

    const windows = within(await dialog.findByRole("region", { name: "Windows" }));
    expect(dialog.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual([
      "Windows",
      "Mac",
      "Linux",
    ]);
    expect(windows.getByRole("link", { name: "Download for Windows" }).getAttribute("href")).toBe(
      "https://outpost.example.com/download/windows/1",
    );
    expect(windows.getByLabelText<HTMLInputElement>("Windows download link").value).toBe(
      "https://outpost.example.com/download/windows/1",
    );
    await user.click(windows.getByRole("button", { name: "Copy Windows install command" }));
    expect(await navigator.clipboard.readText()).toBe("install windows 1");
    expect(created).toEqual([
      { company_id: ACME.id, site_id: OFFICE.id, expires_in_days: 7, max_uses: null },
    ]);
    expect(revoked).toEqual([]);

    await user.click(dialog.getByRole("button", { name: "Options" }));
    await user.type(dialog.getByLabelText("Uses"), "25");
    expect(await dialog.findByDisplayValue("install linux 2")).toBeTruthy();
    expect(created).toHaveLength(2);
    expect(created[1]).toMatchObject({ max_uses: 25 });
    expect(revoked).toEqual([["token-1", { if_unused: true }]]);

    // Closing keeps the last one: its command may be in use.
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(revoked).toHaveLength(1);
  });

  it("says to add a site first, and passes on why a token is refused", async () => {
    respond("GET", "/api/v1/companies/{id}/sites", 200, []);
    const { user, dialog } = await openDialog();
    await user.click(dialog.getByRole("combobox", { name: "Company" }));
    await user.click(await screen.findByRole("option", { name: "Acme Corp" }));
    expect(
      (await dialog.findByRole("link", { name: "Add a site first" })).getAttribute("href"),
    ).toBe(`/companies/${String(ACME.short_id)}/sites`);
  });

  it("links to the settings when the site URL is missing", async () => {
    respond("POST", "/api/v1/rmm/enrollment-tokens", 409, {
      code: "site_url_required",
      detail: "Set the site URL first.",
    });
    const { user, dialog } = await openDialog();
    await user.click(dialog.getByRole("combobox", { name: "Company" }));
    await user.click(await screen.findByRole("option", { name: "Acme Corp" }));
    await waitFor(() => {
      expect(dialog.getByRole<HTMLInputElement>("combobox", { name: "Site" }).disabled).toBe(false);
    });
    await user.click(dialog.getByRole("combobox", { name: "Site" }));
    await user.click(await screen.findByRole("option", { name: "Office" }));
    expect(await dialog.findByText(/Set the site URL first/)).toBeTruthy();
    expect(dialog.getByRole("link", { name: "Open Settings" }).getAttribute("href")).toBe(
      "/settings/general",
    );
  });

  it("lists the tokens and revokes one", async () => {
    let tokens = [
      {
        id: "token-9",
        name: "",
        company_id: ACME.id,
        company_name: "Acme Corp",
        site: OFFICE,
        created_at: "2026-03-01T00:00:00Z",
        expires_at: "2099-03-08T00:00:00Z",
        max_uses: 10,
        uses: 3,
      },
    ];
    respondWith("GET", "/api/v1/rmm/enrollment-tokens", () => result(200, tokens));
    respondWith("DELETE", "/api/v1/rmm/enrollment-tokens/{id}", (_body, request) => {
      revoked.push([request.params?.path?.id, request.params?.query]);
      tokens = [];
      return result(204);
    });
    const { user, dialog } = await openDialog();
    await user.click(dialog.getByRole("tab", { name: "Tokens" }));
    expect(await dialog.findByText("3 of 10")).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: /^Revoke the token for Office/ }));
    expect(await dialog.findByText("No enrollment tokens.")).toBeTruthy();
    expect(revoked).toEqual([["token-9", {}]]);
  });
});
