// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { Schemas } from "../api/client";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, device, OFFICE, site } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, companyPage, renderApp, signIn } from "../test/render";
import { duration } from "./units";

beforeAll(async () => {
  await import("./DevicePage");
}, 60_000);

vi.mock("../api/client", () => import("../test/apiMock"));

const GB = 2 ** 30;
const HOST = device(1, "pve-1", { device_type: "hypervisor", os_family: "linux" });
const WEB = device(2, "web-1", { device_type: "server", is_virtual: true });

function guest(id: string, name: string, over: Partial<Schemas["GuestView"]> = {}) {
  return {
    kind: "virtual_machine",
    id,
    name,
    state: "stopped",
    state_word: "",
    processors: 2,
    memory_bytes: 4 * GB,
    memory_used_bytes: null,
    storage_bytes: 32 * GB,
    started_at: null,
    os: "",
    device: null,
    ...over,
  } satisfies Schemas["GuestView"];
}

let guests: Schemas["GuestView"][];
let reported: string | null;
let hypervisor: Schemas["HypervisorView"] | null;

beforeEach(() => {
  resetApi();
  signIn(ADA);
  reported = "2026-12-01T10:00:00Z";
  hypervisor = null;
  guests = [
    guest("100", "web", {
      state: "running",
      memory_used_bytes: GB,
      started_at: new Date(Date.now() - (26 * 60 + 5) * 60_000).toISOString(),
      os: "Debian GNU/Linux 12",
      device: {
        id: WEB.id,
        short_id: WEB.short_id,
        name: WEB.name,
        agent: WEB.agents.rmm,
        open_alerts: 0,
      },
    }),
    guest("101", "proxy", { kind: "container" }),
    guest("102", "db", { state: "other", state_word: "io-error" }),
  ];
  respondWith("GET", "/api/v1/rmm/devices/{id}", (_body, request) =>
    result(200, request.params?.path?.id === String(HOST.short_id) ? HOST : WEB),
  );
  respondWith("GET", "/api/v1/rmm/devices/{id}/guests", () =>
    result(200, { items: guests, reported_at: reported }),
  );
  respondWith("GET", "/api/v1/rmm/devices/{id}/hypervisor", () => result(200, { hypervisor }));
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, { items: [] });
  respond("GET", "/api/v1/rmm/alerts", 200, { items: [], matching: 0, total: 0 });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, { ...ACME, primary_site: null });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
});

async function openTab() {
  const user = userEvent.setup();
  renderApp(`/devices/${String(HOST.short_id)}`);
  await user.click(await screen.findByRole("tab", { name: "Virtual Machines" }, { timeout: 4000 }));
  return user;
}

const table = () => within(screen.getByRole("table", { name: "Virtual Machines" }));
const names = () =>
  table()
    .getAllByRole("row")
    .slice(1)
    .map((r) => within(r).getAllByRole("cell")[0]?.textContent);

describe("a hypervisor", () => {
  it("lists its virtual machines, with a link to those that are devices", async () => {
    const user = await openTab();
    await screen.findByRole("table", { name: "Virtual Machines" });
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "Overview",
      "Inventory",
      "Software",
      "Virtual Machines",
      "Alerts",
      "Patching",
      "Tasks",
      "Remote Sessions",
      "Settings",
    ]);
    expect(screen.getByRole("group", { name: "Counts" }).textContent).toBe(
      "Total 3Running 1Stopped 1",
    );
    expect(names()).toEqual(["db", "proxy", "web"]);
    const row = within(table().getByText("web").closest("tr") as HTMLElement);
    expect(row.getAllByRole("cell").map((c) => c.textContent)).toEqual([
      "web",
      "Running",
      "Virtual Machine",
      "2",
      "1.0 GB of 4.0 GB",
      "32.0 GB",
      "1 d 2 h",
      "Debian GNU/Linux 12",
    ]);
    expect(row.getByRole("link", { name: "web" }).getAttribute("href")).toBe(
      `/devices/${String(WEB.short_id)}`,
    );
    expect(row.getByRole("img", { name: /^Offline/ })).toBeTruthy();
    // Those that are no device one may see are only names.
    expect(table().getAllByRole("link")).toHaveLength(1);
    expect(table().getByText("Io-error")).toBeTruthy();
    expect(screen.getByText(/^Last reported /)).toBeTruthy();

    await user.click(table().getByRole("button", { name: "Kind" }));
    expect(names()[0]).toBe("proxy");
    await user.type(screen.getByLabelText("Search virtual machines"), "B");
    expect(names().sort()).toEqual(["db", "web"]);
    await user.click(screen.getByRole("combobox", { name: "State" }));
    await user.click(await screen.findByRole("option", { name: "Running", hidden: true }));
    expect(names()).toEqual(["web"]);
  });

  it("shows changes as they come", async () => {
    await openTab();
    await screen.findByRole("table", { name: "Virtual Machines" });
    sendEvent({
      type: "status",
      device_id: WEB.id,
      agent: "rmm",
      online: true,
      last_seen_at: "2026-12-01T10:00:00Z",
    });
    expect(await table().findByRole("img", { name: "Online" })).toBeTruthy();
    guests = guests.slice(1);
    sendEvent({ type: "guests", device_ids: [HOST.id] });
    await waitFor(() => {
      expect(names()).toEqual(["db", "proxy"]);
    });
    guests = [];
    sendEvent({ type: "guests", device_ids: [HOST.id] });
    expect(await screen.findByText("There are no virtual machines.")).toBeTruthy();
  });

  it("says when it has not reported them yet", async () => {
    reported = null;
    guests = [];
    await openTab();
    expect(await screen.findByText("The device has not reported this yet.")).toBeTruthy();
  });
});

describe("a virtual machine", () => {
  const facts = () => within(screen.getByRole("region", { name: "Device" }));

  it("leads to its hypervisor, once that is known", async () => {
    renderApp(`/devices/${String(WEB.short_id)}`);
    expect(await screen.findByText("Server (Virtual)", {}, { timeout: 4000 })).toBeTruthy();
    expect(screen.queryByRole("tab", { name: "Virtual Machines" })).toBeNull();
    expect(facts().queryByText("Hypervisor")).toBeNull();
    hypervisor = { id: HOST.id, short_id: HOST.short_id, name: HOST.name };
    sendEvent({ type: "guests", device_ids: [WEB.id] });
    const link = await facts().findByRole("link", { name: "pve-1" });
    expect(link.getAttribute("href")).toBe(`/devices/${String(HOST.short_id)}`);
    expect(facts().getByText("Hypervisor")).toBeTruthy();
  });
});

it("says how long something runs", () => {
  expect(duration(0)).toBe("0 min");
  expect(duration(90 * 60_000)).toBe("1 h 30 min");
  expect(duration(49 * 3_600_000)).toBe("2 d 1 h");
});
