// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The browser's end of a terminal: a WebSocket that is made again when it is
// lost, and the bounds on what is under way in each direction.

import { api, type Schemas } from "../api/client";
import { ApiProblem } from "../api/problem";
import { unwrap } from "../api/unwrap";

export type Shell = Schemas["TerminalShell"];

export type State =
  | { kind: "connecting" }
  | { kind: "connected" }
  /** The connection was lost; the shell is kept for half a minute. */
  | { kind: "reconnecting" }
  | { kind: "ended"; reason: string };

interface Size {
  columns: number;
  rows: number;
}

interface Options {
  device: string;
  /** Null: the system's usual one. */
  shell: Shell | null;
  size: () => Size;
  /** Shows bytes, and calls back once they are. */
  write: (data: Uint8Array, drawn: () => void) => void;
  /** What was shown is not all there any more: begin with an empty screen. */
  clear: () => void;
  onState: (state: State) => void;
  onShell: (shell: Shell) => void;
}

type FromServer =
  | { type: "attached"; position: number }
  | { type: "typed"; bytes: number }
  | { type: "ended"; reason: string };

/** One message of what was typed, in bytes. */
const FRAME = 16 * 1024;
/** How much may be typed that the device has not taken yet. */
const AHEAD = 64 * 1024;
/** What was drawn is told at least this often, in bytes and milliseconds. */
const TELL_EVERY = 32 * 1024;
const TELL_AFTER = 50;
/** For how long the server keeps a shell whose browser is gone. */
const KEPT_FOR = 30_000;
const TRY_EVERY = 1000;

const encoder = new TextEncoder();

/** The session of each device in this tab, so that a reload finds it again. */
const remembered = (device: string) => `outpost.terminal.${device}`;

export class Connection {
  private readonly o: Options;
  private id: string | null = null;
  private socket: WebSocket | null = null;
  private closed = false;
  private timer: number | undefined;
  private lostAt: number | null = null;

  /** Where in all that the shell shows the next byte is. */
  private received = 0;
  private drawn = 0;
  private told = 0;
  private telling: number | undefined;

  private queue: Uint8Array[] = [];
  /** On this connection: what was sent, and what the device has taken. */
  private sent = 0;
  private taken = 0;

  constructor(options: Options) {
    this.o = options;
  }

  /** Goes on with this tab's terminal on the device, or opens one. */
  async start(fresh: boolean): Promise<void> {
    this.o.onState({ kind: "connecting" });
    try {
      const kept = fresh ? null : window.sessionStorage.getItem(remembered(this.o.device));
      const address = (kept === null ? null : await this.attach(kept)) ?? (await this.open());
      if (address === null) return;
      this.connect(address);
    } catch (e) {
      this.end(e instanceof ApiProblem ? e.message : "The server could not be reached.");
    }
  }

  private async attach(id: string): Promise<string | null> {
    const answer = await api.POST("/api/v1/rmm/terminal-sessions/{id}/attach", {
      params: { path: { id } },
    });
    if (answer.data === undefined) return null;
    this.id = answer.data.id;
    this.o.onShell(answer.data.shell);
    return answer.data.address;
  }

  private async open(): Promise<string | null> {
    const { device, shell, size } = this.o;
    const session = unwrap(
      await api.POST("/api/v1/rmm/devices/{id}/terminal", {
        params: { path: { id: device } },
        body: { shell, ...size() },
      }),
    );
    if (this.closed) {
      // Left while it was being opened.
      void this.discard(session.id);
      return null;
    }
    this.id = session.id;
    window.sessionStorage.setItem(remembered(device), session.id);
    this.o.onShell(session.shell);
    return session.address;
  }

  private connect(address: string): void {
    if (this.closed) return;
    const url = new URL(address, window.location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const socket = new WebSocket(url);
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    this.sent = 0;
    this.taken = 0;
    socket.onmessage = (event: MessageEvent<ArrayBuffer | string>) => {
      if (this.socket !== socket) return;
      if (typeof event.data === "string") this.heard(JSON.parse(event.data) as FromServer);
      else this.show(new Uint8Array(event.data));
    };
    socket.onclose = () => {
      if (this.socket !== socket) return;
      this.socket = null;
      if (!this.closed) this.lost();
    };
  }

  private heard(message: FromServer): void {
    switch (message.type) {
      case "attached":
        if (message.position !== this.received) this.o.clear();
        this.received = message.position;
        this.drawn = message.position;
        this.told = message.position;
        this.lostAt = null;
        this.o.onState({ kind: "connected" });
        this.resize();
        this.flush();
        break;
      case "typed":
        this.taken = message.bytes;
        this.flush();
        break;
      case "ended":
        this.end(message.reason);
        break;
    }
  }

  private show(data: Uint8Array): void {
    this.received += data.length;
    const upTo = this.received;
    this.o.write(data, () => {
      this.drawn = Math.max(this.drawn, upTo);
      if (this.drawn - this.told >= TELL_EVERY) this.tell();
      else {
        this.telling ??= window.setTimeout(() => {
          this.tell();
        }, TELL_AFTER);
      }
    });
  }

  /** The server sends no more than a window beyond what was drawn. */
  private tell(): void {
    window.clearTimeout(this.telling);
    this.telling = undefined;
    if (this.drawn === this.told) return;
    this.told = this.drawn;
    this.send({ type: "drawn", position: this.drawn });
  }

  private send(message: object): void {
    if (this.socket?.readyState === WebSocket.OPEN) this.socket.send(JSON.stringify(message));
  }

  type(text: string): void {
    this.typeBytes(encoder.encode(text));
  }

  typeBytes(bytes: Uint8Array): void {
    if (this.closed) return;
    for (let at = 0; at < bytes.length; at += FRAME) {
      this.queue.push(bytes.slice(at, at + FRAME));
    }
    this.flush();
  }

  /** Sends what was typed, as far as the device keeps up. */
  private flush(): void {
    while (this.socket?.readyState === WebSocket.OPEN && this.sent - this.taken < AHEAD) {
      const next = this.queue.shift();
      if (next === undefined) return;
      this.sent += next.length;
      this.socket.send(next);
    }
  }

  resize(): void {
    this.send({ type: "size", ...this.o.size() });
  }

  private lost(): void {
    this.lostAt ??= Date.now();
    this.o.onState({ kind: "reconnecting" });
    this.timer = window.setTimeout(() => {
      void this.again();
    }, TRY_EVERY);
  }

  private async again(): Promise<void> {
    if (this.closed || this.id === null) return;
    try {
      const address = await this.attach(this.id);
      if (address !== null) {
        this.connect(`${address}&position=${String(this.received)}`);
        return;
      }
      this.end("The connection was lost, and the shell has ended.");
    } catch {
      // The server cannot be reached.
      if (Date.now() - (this.lostAt ?? 0) > KEPT_FOR) this.end("The connection was lost.");
      else this.lost();
    }
  }

  private async discard(id: string): Promise<void> {
    await api
      .DELETE("/api/v1/rmm/terminal-sessions/{id}", { params: { path: { id } } })
      .catch(() => undefined);
  }

  /** Ends the shell, with everything it started. */
  disconnect(): void {
    if (this.closed) return;
    const { id } = this;
    if (this.socket?.readyState === WebSocket.OPEN) this.send({ type: "end" });
    else if (id !== null) void this.discard(id);
    this.end("You disconnected.");
  }

  private end(reason: string): void {
    if (this.closed) return;
    window.sessionStorage.removeItem(remembered(this.o.device));
    this.leave();
    this.o.onState({ kind: "ended", reason });
  }

  /** Leaves the shell as it is: the server ends it unless this tab comes back. */
  leave(): void {
    this.closed = true;
    window.clearTimeout(this.timer);
    window.clearTimeout(this.telling);
    this.queue = [];
    const { socket } = this;
    this.socket = null;
    socket?.close();
  }
}
