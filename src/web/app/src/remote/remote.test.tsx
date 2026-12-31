// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { components } from "../api/schema";
import type { ServerPermission } from "../auth/permissions";
import { resetApi, respond, respondWith, result } from "../test/apiMock";
import { ACME, OFFICE, device, site, type Device } from "../test/devices";
import { sendEvent } from "../test/events";
import { ADA, GRACE, companyPage, renderApp, signIn } from "../test/render";
import { openViewer } from "./open";
import type { RemoteSessionEvent, RemoteSessionView } from "./queries";

// The page's charts and terminal take long to load on a busy machine.
beforeAll(async () => {
  await import("../devices/DevicePage");
}, 60_000);

vi.mock("../api/client", () => import("../test/apiMock"));
vi.mock("./open", () => ({ openViewer: vi.fn() }));

const LINK = "outpost://session?server=rmm.example.com&ticket=abc";
const AGENTS = device(1, "").agents;
const READY = { ...AGENTS, remote: { ...AGENTS.remote, online: true } };
const FRONT = device(1, "FRONT-DESK", { agents: READY });

function session(over: Partial<RemoteSessionView> = {}): RemoteSessionView {
  return {
    id: "0192f0c4-0000-7000-8000-0000000000e1",
    device_id: FRONT.id,
    user: { id: GRACE.id, name: "Grace Hopper" },
    ip: "203.0.113.9",
    created_at: "2026-03-04T05:06:00Z",
    started_at: null,
    waiting_since: null,
    ended_at: null,
    end_reason: null,
    bytes_to_viewer: 0,
    bytes_to_device: 0,
    path: "relay",
    codec: "",
    lacks_h264: "",
    encoder: "",
    capture: "",
    asked_at: null,
    answer: null,
    answered_at: null,
    asked_person: "",
    ended_by_person: false,
    ...over,
  };
}

const used = (
  id: number,
  what: string,
  over: Partial<RemoteSessionEvent> = {},
): RemoteSessionEvent => ({
  id,
  at: "2026-03-03T05:06:10Z",
  what,
  on: null,
  pages: null,
  transfer: null,
  ...over,
});

const VIEWERS: components["schemas"]["ViewerDownload"][] = [
  { system: "windows", format: "file", path: "/download/viewer/windows" },
  { system: "linux", format: "deb", path: "/download/viewer/linux.deb" },
  { system: "linux", format: "rpm", path: "/download/viewer/linux.rpm" },
  { system: "linux", format: "file", path: "/download/viewer/linux" },
];

/** What the browser says it runs on. */
function visitsFrom(system: string) {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(`Mozilla/5.0 (${system})`);
}

let shown: Device;
let latest: RemoteSessionView;
let started: number;

beforeEach(() => {
  resetApi();
  vi.mocked(openViewer).mockClear();
  signIn(ADA);
  shown = FRONT;
  latest = session();
  started = 0;
  respondWith("GET", "/api/v1/rmm/devices", () =>
    result(200, { items: [shown], matching: 1, total: 1 }),
  );
  respondWith("GET", "/api/v1/rmm/devices/{id}", () => result(200, shown));
  respond("GET", "/api/v1/rmm/groups", 200, { items: [] });
  respond("GET", "/api/v1/rmm/devices/{id}/groups", 200, { items: [] });
  respond("GET", "/api/v1/companies", 200, companyPage([ACME]));
  respond("GET", "/api/v1/companies/{id}/sites", 200, [site(OFFICE)]);
  respondWith("POST", "/api/v1/remote/devices/{id}/sessions", () => {
    started += 1;
    return result(201, {
      id: latest.id,
      link: LINK,
      expires_at: "2099-01-01T00:00:00Z",
      viewers: VIEWERS,
    });
  });
  respondWith("GET", "/api/v1/remote/sessions/{id}", () => result(200, { ...latest, events: [] }));
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function openMenu() {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  renderApp("/devices");
  await user.click(await screen.findByRole("button", { name: "Remote for FRONT-DESK" }));
  const item = await screen.findByRole<HTMLButtonElement>("menuitem", {
    name: "Remote Desktop",
  });
  return { user, item };
}

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("Remote Desktop", () => {
  it("opens the viewer, and says nothing more once it has joined", async () => {
    const { user, item } = await openMenu();
    await user.click(item);
    await waitFor(() => {
      expect(openViewer).toHaveBeenCalledWith(LINK);
    });
    latest = session({ started_at: "2026-03-04T05:06:02Z" });
    await pass(20_000);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(started).toBe(1);
  });

  it("offers the viewer when none answers, and tries again", async () => {
    visitsFrom("Windows NT 10.0; Win64; x64");
    const { user, item } = await openMenu();
    await user.click(item);
    await waitFor(() => {
      expect(openViewer).toHaveBeenCalledTimes(1);
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    await pass(6000);
    const dialog = within(await screen.findByRole("dialog", { name: "Remote Desktop" }));
    expect(dialog.getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual(
      VIEWERS.map((viewer) => viewer.path),
    );
    await user.click(dialog.getByRole("button", { name: "Try Again" }));
    await waitFor(() => {
      expect(openViewer).toHaveBeenCalledTimes(2);
    });
    expect(started).toBe(2);
    latest = session({ started_at: "2026-03-04T05:06:30Z" });
    await pass(20_000);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each([
    ["X11; Linux x86_64", "Debian, Ubuntu (.deb)", null],
    ["Macintosh; Intel Mac OS X 10_15_7", "Windows", "There is no viewer for macOS yet."],
  ])("offers the visitor's own system first: %s", async (system, first, says) => {
    visitsFrom(system);
    const { user, item } = await openMenu();
    await user.click(item);
    await pass(6000);
    const dialog = within(await screen.findByRole("dialog", { name: "Remote Desktop" }));
    const [link] = dialog.getAllByRole("link");
    expect(link?.textContent).toBe(first);
    if (says !== null) expect(dialog.getByText(says)).toBeTruthy();
  });

  it("says why the server starts none", async () => {
    respond("POST", "/api/v1/remote/devices/{id}/sessions", 409, {
      code: "in_use",
      status: 409,
      title: "Conflict",
      detail: "Grace Hopper has a session with this device.",
    });
    const { user, item } = await openMenu();
    await user.click(item);
    const dialog = within(await screen.findByRole("dialog", { name: "Remote Desktop" }));
    expect(dialog.getByText("Grace Hopper has a session with this device.")).toBeTruthy();
    expect(dialog.queryByRole("link")).toBeNull();
    expect(openViewer).not.toHaveBeenCalled();
  });

  const without: ServerPermission[] = ["terminal.connect"];
  it.each<[string, Partial<Device>, ServerPermission[] | undefined]>([
    [
      "Not available on macOS yet",
      {
        os_family: "macos",
        remote_desktop: {
          state: "not_available",
          can_begin: false,
          note: "Not available on macOS yet",
        },
      },
      undefined,
    ],
    [
      "This device has no desktop",
      {
        os_family: "linux",
        remote_desktop: {
          state: "no_desktop",
          can_begin: false,
          note: "This device has no desktop",
        },
      },
      undefined,
    ],
    ["You do not have the permission to connect", {}, without],
    [
      "The policy Default has Remote Access off",
      { policy: { ...FRONT.policy, remote_access: false } },
      undefined,
    ],
    ["The device's remote agent is offline", { agents: AGENTS }, undefined],
  ])("is off with the reason: %s", async (why, over, permissions) => {
    signIn(ADA, permissions);
    shown = device(1, "FRONT-DESK", { agents: READY, ...over });
    const { user, item } = await openMenu();
    expect(item.disabled).toBe(true);
    await user.hover(item.parentElement as HTMLElement);
    expect(await screen.findByText(why)).toBeTruthy();
  });

  it("says on the device's page how it stands, and what the device cannot do", async () => {
    respond("GET", "/api/v1/remote/devices/{id}/abilities", 200, {
      items: [
        { can: "restart", unavailable: null },
        { can: "safe_mode", unavailable: "Linux has no safe mode." },
      ],
    });
    const page = `/devices/${String(FRONT.short_id)}`;
    const { unmount } = renderApp(page);
    const part = async () =>
      within(await screen.findByRole("region", { name: "Outpost Remote Agent" }));
    expect((await part()).getByText("Ready")).toBeTruthy();
    expect(
      await (await part()).findByText("Reboot to Safe Mode: Linux has no safe mode."),
    ).toBeTruthy();
    unmount();
    shown = device(1, "FRONT-DESK", {
      agents: READY,
      os_family: "linux",
      remote_desktop: {
        state: "no_desktop",
        can_begin: false,
        note: "This device has no desktop",
      },
    });
    renderApp(page);
    expect((await part()).getByText("This device has no desktop")).toBeTruthy();
    const help = (await part()).getByRole("link", { name: "What to do" });
    expect(help.getAttribute("href")).toContain("#remote-desktop-on-linux");
  });

  it("marks a device somebody is connected to, as it happens", async () => {
    renderApp("/devices");
    await screen.findByRole("table", { name: "Devices" });
    expect(screen.queryByRole("img", { name: "Grace Hopper is connected" })).toBeNull();
    const remote_user = {
      session_id: latest.id,
      user_id: GRACE.id,
      user_name: "Grace Hopper",
    };
    sendEvent({ type: "remote_session", device_id: FRONT.id, remote_user });
    expect(await screen.findByRole("img", { name: "Grace Hopper is connected" })).toBeTruthy();
    sendEvent({
      type: "remote_session",
      device_id: FRONT.id,
      remote_user: null,
    });
    await waitFor(() => {
      expect(screen.queryByRole("img", { name: "Grace Hopper is connected" })).toBeNull();
    });
  });
});

describe("Remote Sessions", () => {
  const OVER = session({
    id: "0192f0c4-0000-7000-8000-0000000000e2",
    user: { id: ADA.id, name: "Ada Lovelace" },
    started_at: "2026-03-03T05:06:00Z",
    ended_at: "2026-03-03T05:08:05Z",
    end_reason: "the viewer was closed",
  });
  let all: RemoteSessionView[];

  beforeEach(() => {
    all = [session({ started_at: "2026-03-04T05:06:00Z" }), OVER];
    respondWith("GET", "/api/v1/remote/devices/{id}/sessions", () => result(200, { items: all }));
    respond("GET", "/api/v1/remote/devices/{id}/credentials", 200, { items: [] });
  });

  async function openTab() {
    const user = userEvent.setup();
    renderApp(`/devices/${String(FRONT.short_id)}`);
    await user.click(await screen.findByRole("tab", { name: "Remote Sessions" }));
    const table = within(await screen.findByRole("table", { name: "Remote Sessions" }));
    return { user, table };
  }

  it("lists who, how long and how it ended, and ends one that runs", async () => {
    const ended: unknown[] = [];
    respondWith("DELETE", "/api/v1/remote/sessions/{id}", (_body, request) => {
      ended.push(request.params?.path?.id);
      all = [
        session({
          started_at: "2026-03-04T05:06:00Z",
          ended_at: "2026-03-04T05:07:00Z",
          end_reason: "Ada Lovelace ended it",
        }),
        OVER,
      ];
      return result(204);
    });
    const { user, table } = await openTab();
    const past = within(table.getByText("Ada Lovelace").closest("tr") as HTMLElement);
    expect(past.getByText("2 min 5 s")).toBeTruthy();
    expect(past.getByText("The viewer was closed")).toBeTruthy();
    expect(past.queryByRole("button")).toBeNull();
    expect(table.getByText("Running")).toBeTruthy();
    await user.click(table.getByRole("button", { name: "End the session of Grace Hopper" }));
    expect(await table.findByText("Ada Lovelace ended it")).toBeTruthy();
    expect(ended).toEqual([latest.id]);
    expect(table.queryByRole("button", { name: /^End the session/ })).toBeNull();
  });

  it("says that a device which restarts is waited for", async () => {
    all = [
      session({ started_at: "2026-03-04T05:06:00Z", waiting_since: "2026-03-04T05:07:00Z" }),
      OVER,
    ];
    const { table } = await openTab();
    expect(table.getByText("Waiting for the device")).toBeTruthy();
  });

  it("says that the person at the device is asked, and what they answered", async () => {
    const asked = { ...session(), asked_at: "2026-03-04T05:06:01Z", asked_person: "anna" };
    all = [asked, OVER];
    respondWith("GET", "/api/v1/remote/sessions/{id}", () =>
      result(200, {
        ...asked,
        answer: "allowed",
        answered_at: "2026-03-04T05:06:09Z",
        ended_at: "2026-03-04T05:07:00Z",
        end_reason: "The person at the device ended the session",
        ended_by_person: true,
        events: [used(1, "permission", { on: false }), used(2, "permission", { on: true })],
      }),
    );
    const { user, table } = await openTab();
    expect(table.getByText("Waiting for the person at the device")).toBeTruthy();
    await user.click(table.getByRole("link", { name: "Grace Hopper" }));
    const about = within(await screen.findByRole("region", { name: "About" }));
    expect(about.getByText("Allowed")).toBeTruthy();
    expect(about.getByText("anna")).toBeTruthy();
    expect(about.getByText("The person at the device ended the session")).toBeTruthy();
    expect(about.getByText("The person at the device")).toBeTruthy();
    const rows = within(screen.getByRole("table", { name: "What was used" })).getAllByRole("row");
    expect(rows.slice(1).map((r) => r.textContent)).toEqual([
      expect.stringMatching(/Permission for another logon sessionNot allowed$/),
      expect.stringMatching(/Permission for another logon sessionAllowed$/),
    ]);
  });

  it("says once how a device without H.264 gets it", async () => {
    const own = { ...OVER, codec: "tiles", lacks_h264: "device" };
    all = [session(), own, { ...own, id: "0192f0c4-0000-7000-8000-0000000000e9" }];
    await openTab();
    expect(screen.getAllByText(/Install-WindowsFeature Server-Media-Foundation/)).toHaveLength(1);
  });

  it("does not when the viewer lacks it, or the device has it by now", async () => {
    all = [{ ...OVER, codec: "tiles", lacks_h264: "viewer" }];
    await openTab();
    expect(screen.queryByText(/Media Foundation/)).toBeNull();
  });

  it("has a page for each, with what was used in it", async () => {
    const events: RemoteSessionEvent[] = [
      used(1, "blank_screens", { on: true }),
      used(2, "secure_attention"),
      used(3, "printed", { pages: 3 }),
      used(4, "blank_screens", { on: false }),
    ];
    respondWith("GET", "/api/v1/remote/sessions/{id}", (_body, request) => {
      expect(request.params?.path?.id).toBe(OVER.id);
      return result(200, {
        ...OVER,
        codec: "tiles",
        encoder: "Outpost Tiles",
        capture: "GDI",
        bytes_to_viewer: 5_000_000,
        events,
      });
    });
    const { user, table } = await openTab();
    await user.click(table.getByRole("link", { name: "Ada Lovelace" }));
    const about = within(await screen.findByRole("region", { name: "About" }));
    expect(about.getByText("The viewer was closed")).toBeTruthy();
    expect(about.getByText("Through the server")).toBeTruthy();
    expect(about.getByText("Not asked for")).toBeTruthy();
    expect(about.getAllByText("Outpost Tiles")).toHaveLength(2);
    const rows = within(screen.getByRole("table", { name: "What was used" })).getAllByRole("row");
    expect(rows.slice(1).map((r) => r.textContent)).toEqual([
      expect.stringMatching(/Blank Guest MonitorOn$/),
      expect.stringMatching(/Send Ctrl\+Alt\+Del$/),
      expect.stringMatching(/Printed3 pages$/),
      expect.stringMatching(/Blank Guest MonitorOff$/),
    ]);
  });

  it("shows which files went where, page by page", async () => {
    const transfer = {
      to_device: true,
      folder: "C:\\Setup",
      files: 201,
      bytes: 4_000_000,
      failed: 1,
      ended: "done",
    };
    respondWith("GET", "/api/v1/remote/sessions/{id}", () =>
      result(200, { ...OVER, events: [used(7, "transfer", { transfer })] }),
    );
    const file = (path: string) => ({
      at: "2026-03-03T05:06:10Z",
      path,
      size: 1000,
      sha256: "ab".repeat(32),
    });
    respondWith("GET", "/api/v1/remote/sessions/{id}/transfers/{event}/files", (_body, request) => {
      expect(request.params?.path?.event).toBe(7);
      return request.params?.query?.after === 0
        ? result(200, { items: [file("C:\\Setup\\one.txt")], next: 40 })
        : result(200, { items: [file("C:\\Setup\\two.txt")], next: null });
    });
    const { user, table } = await openTab();
    await user.click(table.getByRole("link", { name: "Ada Lovelace" }));
    const files = within(await screen.findByRole("table", { name: "File Transfer" }));
    expect(files.getByText("To the device")).toBeTruthy();
    expect(files.getByText("201, 1 failed")).toBeTruthy();
    expect(files.getByText("Done")).toBeTruthy();
    expect(screen.queryByRole("table", { name: "What was used" })).toBeNull();
    await user.click(files.getByRole("button", { name: "Show Files" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Files" }));
    expect(await dialog.findByText("C:\\Setup\\one.txt")).toBeTruthy();
    await user.click(dialog.getByRole("button", { name: "Show More" }));
    expect(await dialog.findByText("C:\\Setup\\two.txt")).toBeTruthy();
    expect(dialog.queryByRole("button", { name: "Show More" })).toBeNull();
  });

  it("says whose credentials are stored, and has the device forget them", async () => {
    let forgetting = false;
    const asked: unknown[] = [];
    respondWith("GET", "/api/v1/remote/devices/{id}/credentials", () =>
      result(200, {
        items: [
          {
            user: { id: GRACE.id, name: "Grace Hopper" },
            stored_at: "2026-03-03T05:06:10Z",
            forgetting,
          },
        ],
      }),
    );
    respondWith("DELETE", "/api/v1/remote/devices/{id}/credentials/{user}", (_body, request) => {
      asked.push(request.params?.path?.user);
      forgetting = true;
      return result(204);
    });
    const { user } = await openTab();
    const stored = within(await screen.findByRole("table", { name: "Stored Credentials" }));
    await user.click(
      stored.getByRole("button", { name: "Forget the credentials of Grace Hopper" }),
    );
    const dialog = within(await screen.findByRole("dialog", { name: "Forget Credentials" }));
    await user.click(dialog.getByRole("button", { name: "Forget" }));
    expect(await stored.findByText("Forgotten once it is online")).toBeTruthy();
    expect(asked).toEqual([GRACE.id]);
  });

  it("offers no Forget to who may not manage devices", async () => {
    signIn(ADA, ["remote.connect"]);
    respond("GET", "/api/v1/remote/devices/{id}/credentials", 200, {
      items: [
        {
          user: { id: GRACE.id, name: "Grace Hopper" },
          stored_at: "2026-03-03T05:06:10Z",
          forgetting: false,
        },
      ],
    });
    await openTab();
    const stored = within(await screen.findByRole("table", { name: "Stored Credentials" }));
    expect(stored.queryByRole("button")).toBeNull();
  });

  it("offers no End Session to who may not connect", async () => {
    signIn(GRACE);
    const { table } = await openTab();
    expect(table.getByText("Running")).toBeTruthy();
    expect(table.queryByRole("button", { name: /^End the session/ })).toBeNull();
  });
});
