// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { respond, respondWith, resetApi, result } from "../test/apiMock";
import { ACME, device, OFFICE, site } from "../test/devices";
import { sendEvent } from "../test/events";
import { createQueryClient } from "../router";
import { ADA, companyPage, renderApp, signIn } from "../test/render";
import { addSamples, historyRows, LIVE_MS, withGaps, type Sample } from "./metrics";
import { bytes, byteTicks, percent, rate, timeTicks } from "./units";
import { clockText } from "./words";

// Its charts and terminal take long to load on a busy machine; the tests wait
// for what the page does, not for that.
beforeAll(async () => {
  await import("./DevicePage");
}, 60_000);

vi.mock("../api/client", () => import("../test/apiMock"));

const GB = 2 ** 30;
const WEB = device(1, "web-1", {
  alerts: { open: 2, worst: "critical" },
  clock_offset: -300,
});

function sample(at: number, over: Partial<Sample> = {}): Sample {
  return {
    at,
    cpu_percent: 12,
    memory_used: 4 * GB,
    memory_total: 16 * GB,
    swap_used: 0,
    swap_total: 0,
    sent: 1500,
    received: 2_000_000,
    volumes: [{ name: "C:", used: 60 * GB, total: 100 * GB }],
    ...over,
  };
}

let watched: unknown[];

beforeEach(() => {
  resetApi();
  signIn(ADA);
  watched = [];
  respond("GET", "/api/v1/rmm/devices/{id}", 200, WEB);
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, { items: [] });
  respondWith("POST", "/api/v1/rmm/devices/{id}/watch", (body, request) => {
    watched.push([request.params?.path?.id, body]);
    return result(204);
  });
  respond("GET", "/api/v1/rmm/alerts", 200, {
    items: [],
    matching: 0,
    total: 0,
  });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}", 200, {
    ...ACME,
    primary_site: null,
  });
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
});

const card = (name: string) => within(screen.getByRole("region", { name }));

/** A network adapter as an older agent tells of it. */
const ADAPTER = {
  name: "eth0",
  hardware_address: "00:11",
  ip_addresses: [] as string[],
  subnets: [] as string[],
  gateways: [] as string[],
  dhcp_enabled: null,
  dhcp_server: "",
  lease_obtained: null,
  lease_expires: null,
};
/** What older agents do not tell. */
const UNTOLD = {
  tpm: null,
  graphics_cards: null,
  peripherals: null,
  user_accounts: null,
  shares: null,
  not_available: [] as string[],
};

describe("a device's measurements", () => {
  it("are watched once the stream has started, and shown as they come", async () => {
    const user = userEvent.setup();
    renderApp(`/devices/${String(WEB.short_id)}`);
    // The charts' library is loaded with the page, the first time.
    expect(await screen.findByRole("heading", { name: "CPU" }, { timeout: 4000 })).toBeTruthy();
    expect(card("CPU").getByText("The device is offline.")).toBeTruthy();
    expect(watched).toEqual([]);
    sendEvent({ type: "reset" });
    await waitFor(() => {
      expect(watched).toEqual([[WEB.id, { fast: false, replay: true }]]);
    });

    sendEvent({
      type: "samples",
      device_id: WEB.id,
      samples: [sample(1000), sample(6000)],
    });
    expect(await card("CPU").findByText("12%")).toBeTruthy();
    expect(card("Memory").getByText("4.0 GB of 16.0 GB")).toBeTruthy();
    expect(card("Network").getByText("2.0 MB/s in, 1.5 kB/s out")).toBeTruthy();
    expect(card("Disk").getByText("40.0 GB free of 100 GB, 60% used")).toBeTruthy();
    // Those taken every second leave the volumes out.
    sendEvent({
      type: "samples",
      device_id: WEB.id,
      samples: [sample(7000, { cpu_percent: 50, volumes: [] })],
    });
    expect(await card("CPU").findByText("50%")).toBeTruthy();
    expect(card("Disk").getByText("C:")).toBeTruthy();

    await user.click(screen.getByRole("switch", { name: "Every second" }));
    expect(watched.at(-1)).toEqual([WEB.id, { fast: true, replay: true }]);
    const facts = within(screen.getByRole("region", { name: "Device" }));
    expect(facts.getByText("5 minutes behind; its times are corrected")).toBeTruthy();
    // The Device column has the volumes as they are now, too.
    expect(card("Storage").getByText("40.0 GB free of 100 GB, 60% used")).toBeTruthy();

    await user.click(screen.getByRole("tab", { name: "Settings" }));
    const policies = card("Package and Policies");
    expect(policies.getByText("As the default")).toBeTruthy();
    expect(policies.getAllByRole("link").length).toBeGreaterThanOrEqual(2);
  });

  it("have a history, and say when there is none", async () => {
    const user = userEvent.setup();
    const asked: unknown[] = [];
    respondWith("GET", "/api/v1/rmm/devices/{id}/metrics", (_body, request) => {
      asked.push(request.params?.query);
      const disk = request.params?.query?.metric === "disk";
      const point = (value: number) => [{ at: 60, value }];
      return result(200, {
        from: 0,
        to: 3600,
        step: 60,
        series: disk
          ? [
              { kind: "used", label: "/", points: point(30 * GB) },
              { kind: "total", label: "/", points: point(120 * GB) },
            ]
          : [],
      });
    });
    renderApp(`/devices/${String(WEB.short_id)}`);
    await user.click(await screen.findByRole("radio", { name: "24 hours" }));
    expect(await card("CPU").findByText("Nothing was measured in this time.")).toBeTruthy();
    expect(await card("Disk").findByText("90.0 GB free of 120 GB, 25% used")).toBeTruthy();
    expect(asked).toContainEqual({ metric: "cpu", range: "24h" });
    expect(asked).toHaveLength(4);
  });

  it("leave what the device is made of beside them, also while it is offline", async () => {
    respond("GET", "/api/v1/rmm/devices/{id}/hardware", 200, {
      hardware: {
        manufacturer: "Dell Inc.",
        model: "R650",
        serial_number: "ABC123",
        firmware_version: "1.2",
        cpu_model: "Xeon",
        cpu_cores: 8,
        cpu_threads: 16,
        memory_bytes: 16 * GB,
        disks: [],
        volumes: [
          { name: "C:", file_system: "NTFS", size_bytes: 100 * GB, used_bytes: 25 * GB },
          { name: "D:", file_system: "NTFS", size_bytes: 50 * GB, used_bytes: null },
        ],
        adapters: [
          { ...ADAPTER, ip_addresses: ["10.0.0.2", "fd00::1"] },
        ],
        ...UNTOLD,
        reported_at: "2026-03-04T05:06:00Z",
      },
    });
    renderApp(`/devices/${String(WEB.short_id)}`);
    expect(await screen.findByText("Dell Inc. R650")).toBeTruthy();
    for (const text of ["Xeon", "16.0 GB", "ABC123"]) {
      expect(card("Hardware").getByText(text)).toBeTruthy();
    }
    for (const text of ["10.0.0.2", "fd00::1", "00:11"]) {
      expect(card("Network Addresses").getByText(text)).toBeTruthy();
    }
    expect(card("Storage").getByText("75.0 GB free of 100 GB, 25% used")).toBeTruthy();
    expect(card("Storage").getByText("50.0 GB")).toBeTruthy();
    expect(card("Storage").getAllByRole("progressbar")).toHaveLength(1);
  });

  it("say why a part of the inventory is missing", async () => {
    respond("GET", "/api/v1/rmm/devices/{id}/hardware", 200, {
      hardware: {
        manufacturer: "Apple Inc.",
        model: "Mac",
        serial_number: "",
        firmware_version: "",
        cpu_model: "M3",
        cpu_cores: 8,
        cpu_threads: 8,
        memory_bytes: 16 * GB,
        disks: [],
        volumes: [],
        adapters: [ADAPTER, { ...ADAPTER, name: "eth1" }],
        ...UNTOLD,
        shares: [],
        not_available: ["tpm"],
        reported_at: "2026-03-04T05:06:00Z",
      },
    });
    renderApp(`/devices/${String(WEB.short_id)}`);
    await userEvent.click(await screen.findByRole("tab", { name: "Inventory" }));
    const part = async (name: string) => within(await screen.findByRole("region", { name }));
    expect((await part("TPM Details")).getByText("Not available on this system")).toBeTruthy();
    for (const name of ["Graphics Cards", "Peripherals", "User Accounts"]) {
      expect((await part(name)).getByText("Needs a newer agent")).toBeTruthy();
    }
    expect((await part("Shares")).getByText("None")).toBeTruthy();
    expect((await part("Network: eth1")).getByText("eth1")).toBeTruthy();
  });

  it("come with an inventory and searchable software", async () => {
    const user = userEvent.setup();
    respond("GET", "/api/v1/rmm/devices/{id}/hardware", 200, {
      hardware: {
        manufacturer: "Dell Inc.",
        model: "R650",
        serial_number: "",
        firmware_version: "1.2",
        cpu_model: "Xeon",
        cpu_cores: 8,
        cpu_threads: 16,
        memory_bytes: 16 * GB,
        disks: [{ model: "NVMe", size_bytes: 500 * GB, kind: null }],
        volumes: [],
        adapters: [
          {
            ...ADAPTER,
            ip_addresses: ["10.0.0.2", "fd00::1"],
            subnets: ["255.255.255.0", "/64"],
            gateways: ["10.0.0.1"],
            dhcp_enabled: true,
            dhcp_server: "10.0.0.3",
            lease_obtained: "2026-03-04T05:06:00Z",
          },
        ],
        tpm: {
          present: true,
          enabled: true,
          activated: true,
          owned: false,
          manufacturer: "Infineon",
          manufacturer_version: "7.85",
          specification: "2.0",
        },
        graphics_cards: [
          {
            name: "UHD 770",
            width: 1920,
            height: 1080,
            video_processor: "UHD Family",
            availability: "Running",
          },
        ],
        peripherals: [{ kind: "usb", name: "Security Key", description: "" }],
        user_accounts: [
          { name: "ada", kind: "administrator", enabled: true, locked: false },
          { name: "Guest", kind: "guest", enabled: false, locked: null },
        ],
        shares: [
          {
            name: "C$",
            caption: "Default share",
            kind: "folder",
            administrative: true,
            access: "Administrators",
            path: "C:\\",
          },
          {
            name: "data",
            caption: "",
            kind: "folder",
            administrative: false,
            access: "Everyone: Read; Staff: Change",
            path: "D:\\data",
          },
        ],
        not_available: [],
        reported_at: "2026-03-04T05:06:00Z",
      },
    });
    const program = (name: string, installed_on: string | null) => ({
      name,
      version: "1.0",
      publisher: "",
      installed_on,
    });
    respond("GET", "/api/v1/rmm/devices/{id}/software", 200, {
      items: [program("bash", "2026-03-04"), program("zsh", null)],
      reported_at: "2026-03-04T05:06:00Z",
    });
    renderApp(`/devices/${String(WEB.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Inventory" }));
    expect(await screen.findByText("Dell Inc.")).toBeTruthy();
    expect(screen.getByText("8, 16 threads")).toBeTruthy();
    const part = (name: string) => within(screen.getByRole("region", { name }));
    expect(part("Volumes").getByText("None")).toBeTruthy();
    expect(part("TPM Details").getByText("Present: enabled, activated, not owned")).toBeTruthy();
    expect(part("Graphics Cards").getByText("1920 × 1080")).toBeTruthy();
    expect(part("Peripherals").getByText("USB device")).toBeTruthy();
    const network = within(screen.getAllByRole("region", { name: "Network" })[1] ?? document.body);
    for (const text of ["255.255.255.0", "/64", "10.0.0.1", "Yes", "10.0.0.3"]) {
      expect(network.getByText(text)).toBeTruthy();
    }
    expect(part("User Accounts").getByText("Not locked")).toBeTruthy();
    expect(part("User Accounts").getByText("Disabled")).toBeTruthy();
    expect(part("Shares").getByText("Folder (administrative)")).toBeTruthy();
    expect(part("Shares").getByText("Staff: Change")).toBeTruthy();

    await user.click(screen.getByRole("tab", { name: "Software" }));
    const table = within(await screen.findByRole("table", { name: "Software" }));
    expect(table.getAllByRole("row")).toHaveLength(3);
    await user.type(screen.getByLabelText("Search software"), "BASH 1.0");
    await waitFor(() => {
      expect(table.getAllByRole("row")).toHaveLength(2);
    });
    expect(screen.getByText(/1 of 2 match/)).toBeTruthy();
  });
});

describe("samples and history", () => {
  it("keeps each sample once, in order, for five minutes", () => {
    const client = createQueryClient();
    addSamples(client, "d", [sample(5000), sample(10_000)]);
    addSamples(client, "d", [sample(0), sample(5000), sample(LIVE_MS + 5000)]);
    const kept = client.getQueryData<Sample[]>(["samples", "d"]);
    expect(kept?.map((s) => s.at)).toEqual([5000, 10_000, LIVE_MS + 5000]);
  });

  it("draws no line across a gap", () => {
    const rows = withGaps(
      [
        { at: 0, a: 1 },
        { at: 60_000, a: 2 },
        { at: 600_000, a: 3 },
      ],
      60_000,
    );
    expect(rows.map((r) => r.a)).toEqual([1, 2, null, 3]);
    const history = {
      from: 0,
      to: 100,
      step: 60,
      series: [
        { kind: "average" as const, label: "", points: [{ at: 60, value: 1 }] },
        { kind: "maximum" as const, label: "", points: [{ at: 60, value: 2 }] },
        { kind: "total" as const, label: "", points: [{ at: 60, value: 9 }] },
      ],
    };
    expect(historyRows(history, { average: "A", maximum: "M" })).toEqual([
      { at: 60_000, A: 1, M: 2 },
    ]);
  });

  it("puts amounts and times in words", () => {
    expect([bytes(0), bytes(3.1 * GB), bytes(237 * GB), bytes(1.8 * 1024 * GB)]).toEqual([
      "0 B",
      "3.1 GB",
      "237 GB",
      "1.8 TB",
    ]);
    expect([rate(0), rate(999), rate(1_250_000)]).toEqual(["0 B/s", "999 B/s", "1.3 MB/s"]);
    expect([percent(0), percent(3.14), percent(97.4)]).toEqual(["0%", "3.1%", "97%"]);
    expect([clockText(null), clockText(30), clockText(7200)]).toEqual([
      null,
      "Right",
      "2 hours ahead; its times are corrected",
    ]);
  });

  it("puts ticks at round amounts and times", () => {
    expect(byteTicks(15.8 * GB).map(bytes)).toEqual(["0 B", "4.0 GB", "8.0 GB", "12.0 GB"]);
    expect(byteTicks(16 * GB)).toHaveLength(5);
    const hour = 3_600_000;
    const from = new Date(2026, 2, 4, 10, 7).getTime();
    const ticks = timeTicks(from, from + hour);
    expect(ticks.length).toBeGreaterThan(3);
    expect(ticks.length).toBeLessThanOrEqual(7);
    expect(new Date(ticks[0] ?? 0).getMinutes()).toBe(10);
    const day = timeTicks(from, from + 24 * hour).map((t) => new Date(t).getHours());
    expect(day.every((h) => h % 4 === 0)).toBe(true);
  });
});
