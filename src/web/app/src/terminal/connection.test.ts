// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, resetApi, respond } from "../test/apiMock";
import { Connection, type State } from "./connection";

vi.mock("../api/client", () => import("../test/apiMock"));

class Socket {
  static made: Socket[] = [];
  readyState = 1;
  binaryType = "";
  sent: (string | Uint8Array)[] = [];
  onmessage: ((e: { data: string | ArrayBuffer }) => void) | null = null;
  onclose: (() => void) | null = null;
  constructor(readonly url: URL) {
    Socket.made.push(this);
  }
  send(data: string | Uint8Array) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
    this.onclose?.();
  }
  hear(message: object) {
    this.onmessage?.({ data: JSON.stringify(message) });
  }
  get typed() {
    return this.sent.reduce((n, m) => n + (typeof m === "string" ? 0 : m.length), 0);
  }
}

const SESSION = { id: "s1", shell: "login_shell", address: "/connect?ticket=a" };
let states: State[];
let shown: string;
let draw: (() => void)[];

const make = () =>
  new Connection({
    device: "d1",
    shell: null,
    size: () => ({ columns: 80, rows: 24 }),
    write: (data, drawn) => {
      shown += new TextDecoder().decode(data);
      draw.push(drawn);
    },
    clear: () => {
      shown = "";
    },
    onState: (s) => states.push(s),
    onShell: () => undefined,
  });

beforeEach(() => {
  vi.useFakeTimers();
  resetApi();
  Socket.made = [];
  states = [];
  shown = "";
  draw = [];
  window.sessionStorage.clear();
  vi.stubGlobal("WebSocket", Object.assign(Socket, { OPEN: 1 }));
  respond("POST", "/api/v1/rmm/devices/{id}/terminal", 201, SESSION);
  respond("POST", "/api/v1/rmm/terminal-sessions/{id}/attach", 200, {
    ...SESSION,
    address: "/connect?ticket=b",
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const socket = (n: number) => {
  const found = Socket.made[n];
  if (found === undefined) throw new Error("not connected");
  return found;
};
const bytes = (text: string) => new TextEncoder().encode(text).buffer;

describe("A terminal's connection", () => {
  it("holds back what is typed until the device has taken it, and loses nothing", async () => {
    const c = make();
    await c.start(false);
    socket(0).hear({ type: "attached", position: 0 });
    expect(states.map((s) => s.kind)).toEqual(["connecting", "connected"]);
    c.type("x".repeat(100_000));
    expect(socket(0).typed).toBe(65_536);
    expect(socket(0).sent.every((m) => typeof m === "string" || m.length <= 16_384)).toBe(true);
    socket(0).hear({ type: "typed", bytes: 65_536 });
    expect(socket(0).typed).toBe(100_000);
  });

  it("says what was drawn, and goes on from there when it is lost", async () => {
    const c = make();
    await c.start(false);
    socket(0).hear({ type: "attached", position: 0 });
    socket(0).onmessage?.({ data: bytes("hello") });
    draw.forEach((d) => {
      d();
    });
    vi.advanceTimersByTime(50);
    expect(socket(0).sent.at(-1)).toBe('{"type":"drawn","position":5}');

    socket(0).close();
    expect(states.at(-1)?.kind).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(1000);
    expect(socket(1).url.search).toBe("?ticket=b&position=5");
    socket(1).hear({ type: "attached", position: 5 });
    socket(1).onmessage?.({ data: bytes(" again") });
    expect(shown).toBe("hello again");
    expect(states.at(-1)?.kind).toBe("connected");
  });

  it("goes on with the tab's session after a reload, and opens another once that has ended", async () => {
    const first = make();
    await first.start(false);
    first.leave();
    await make().start(false);
    expect(api.POST.mock.calls.map(([path]) => path)).toEqual([
      "/api/v1/rmm/devices/{id}/terminal",
      "/api/v1/rmm/terminal-sessions/{id}/attach",
    ]);
    socket(1).hear({ type: "ended", reason: "The shell exited." });
    expect(states.at(-1)).toEqual({ kind: "ended", reason: "The shell exited." });
    await make().start(false);
    expect(api.POST.mock.calls.at(-1)?.[0]).toBe("/api/v1/rmm/devices/{id}/terminal");
  });

  it("ends the shell on Disconnect, and says why one could not be opened", async () => {
    const c = make();
    await c.start(false);
    socket(0).hear({ type: "attached", position: 0 });
    c.disconnect();
    expect(socket(0).sent.at(-1)).toBe('{"type":"end"}');
    expect(states.at(-1)?.kind).toBe("ended");

    respond("POST", "/api/v1/rmm/devices/{id}/terminal", 409, {
      code: "offline",
      detail: "The device is offline.",
    });
    await make().start(true);
    expect(states.at(-1)).toEqual({ kind: "ended", reason: "The device is offline." });
  });
});
