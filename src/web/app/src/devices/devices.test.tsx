// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Schemas } from "../api/client";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { sendEvent } from "../test/events";
import { ADA, GRACE, company, companyPage, renderApp, signIn } from "../test/render";

vi.mock("../api/client", () => import("../test/apiMock"));

type Device = Schemas["DeviceView"];

const ACME = company("0192f0c4-0000-7000-8000-0000000000a1", "Acme Corp");
const OFFICE = { id: "0192f0c4-0000-7000-8000-0000000000b1", name: "Office" };
const DEPOT = { id: "0192f0c4-0000-7000-8000-0000000000b2", name: "Depot" };

const site = (s: typeof OFFICE) => ({
  ...s,
  address_1: "1 Main St",
  is_primary: false,
  device_count: 1,
});

function device(n: number, name: string, over: Partial<Device> = {}): Device {
  return {
    id: `0192f0c4-0000-7000-8000-0000000000d${String(n)}`,
    short_id: 200000000 + n,
    name,
    friendly_name: name,
    company: { id: ACME.id, short_id: ACME.short_id, name: ACME.name },
    site: OFFICE,
    os_family: "windows",
    os_name: "Windows 11 Pro",
    os_version: "10.0.26100",
    arch: "x86_64",
    device_type: "desktop",
    is_virtual: false,
    last_user: "grace",
    last_restart: "2026-03-04T05:06:00Z",
    agents: {
      rmm: {
        online: false,
        version: "0.2.0",
        first_seen_at: "2026-03-01T00:00:00Z",
        last_seen_at: "2026-03-04T05:06:00Z",
      },
      remote: { online: false, version: null, first_seen_at: null, last_seen_at: null },
    },
    last_ip: "203.0.113.7",
    clock_offset: 0,
    policy: {
      id: "019b6500-0000-7000-8000-000000000000",
      short_id: 100000001,
      name: "Default",
      version: 1,
      source: "default",
      rmm_version: 1,
      remote_version: 1,
      remote_access: true,
    },
    alerts: { open: 0, worst: null },
    created_at: "2026-03-01T00:00:00Z",
    updated_at: "2026-03-01T00:00:00Z",
    archived_at: null,
    ...over,
  };
}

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
    return result(200, { items, matching: items.length, total: devices.length });
  });
  respondWith("GET", "/api/v1/rmm/devices/{id}", (_body, request) => {
    const found = devices.find((d) => String(d.short_id) === request.params?.path?.id);
    return found === undefined ? result(404) : result(200, found);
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

    await user.type(screen.getByLabelText("Search devices"), "web");
    await waitFor(() => {
      expect(counts()).toBe("Total 2Filtered 1Selected 0");
    });
    expect(queries.at(-1)).toMatchObject({ q: "web", sort: "name", order: "asc", offset: 0 });
    await user.click(table.getByRole("button", { name: "Last Restart" }));
    await waitFor(() => {
      expect(queries.at(-1)).toMatchObject({ sort: "last_restart", order: "asc" });
    });
  });

  it("offers Run, Manage and the filters, and Remote for later", async () => {
    const { user, table } = await openDevices();
    expect(screen.getByRole("button", { name: "Filters" })).toBeTruthy();
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["General"]);
    await user.click(screen.getByRole("button", { name: "Run" }));
    expect(within(await screen.findByRole("menu")).queryAllByRole("menuitem")).toEqual([]);
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("menu")).toBeNull();
    });

    await user.click(table.getByRole("button", { name: "Remote for web-1" }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["Terminal", "Remote Desktop"]);
    for (const item of items) expect((item as HTMLButtonElement).disabled).toBe(true);
    await user.hover(items[0]?.parentElement as HTMLElement);
    expect(await screen.findByText("Arrives in a later release")).toBeTruthy();
  });

  it("leaves managing out for users who may not", async () => {
    signIn(GRACE);
    const { table } = await openDevices();
    expect(screen.getByRole("button", { name: "Run" })).toBeTruthy();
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
    const edit = () => table.getByRole("button", { name: /Edit friendly name of FRONT-DESK/ });

    await user.click(edit());
    await user.type(table.getByLabelText("Friendly name of FRONT-DESK"), "nothing{Escape}");
    expect(sent).toEqual([]);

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
    const { table } = await openDevices(`/companies/${String(ACME.short_id)}/devices`);
    expect(screen.getByRole("heading", { level: 2, name: "Devices" })).toBeTruthy();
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
    for (const text of ["Desktop", "Windows 11 Pro 10.0.26100", "x86_64", "grace", "203.0.113.7"]) {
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
    expect((await dialog.findByRole("link", { name: "Add a site first" })).getAttribute("href")).toBe(
      `/companies/${String(ACME.short_id)}/sites`,
    );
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
