// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import "@xterm/xterm/css/xterm.css";

import { Badge, Button, Loader, Select, Text, Title } from "@mantine/core";
import { IconPlugConnectedX, IconRefresh } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { useEffect, useRef, useState } from "react";
import { Pending } from "../components/States";
import { usePageTitle } from "../components/usePageTitle";
import { deviceQueryOptions, type DeviceView } from "../devices/queries";
import { Connection, type Shell, type State } from "./connection";
import classes from "./TerminalPage.module.css";

const SCROLLBACK = 10_000;

const SHELL: Record<Shell, string> = {
  powershell: "PowerShell",
  command_prompt: "Command Prompt",
  login_shell: "Login shell",
};

const WINDOWS: Shell[] = ["powershell", "command_prompt"];

const STATE: Record<State["kind"], { label: string; color: string }> = {
  connecting: { label: "Connecting", color: "gray" },
  connected: { label: "Connected", color: "teal" },
  reconnecting: { label: "Reconnecting", color: "yellow" },
  ended: { label: "Ended", color: "red" },
};

/** A terminal on a device: all there is in its tab. */
export function TerminalPage({ shortId }: { shortId: string }) {
  const device = useQuery(deviceQueryOptions(shortId));
  usePageTitle(device.data === undefined ? "Terminal" : `Terminal on ${device.data.name}`);
  if (device.data === undefined) {
    return (
      <main className={classes.page}>
        <Pending what="The device" error={device.error} />
      </main>
    );
  }
  return <Shown key={device.data.id} device={device.data} />;
}

function Shown({ device }: { device: DeviceView }) {
  // Each opening of a shell is a terminal of its own; the first may go on
  // with the one this tab had before it was loaded again.
  const [opening, setOpening] = useState<{ n: number; shell: Shell | null }>({ n: 0, shell: null });
  const [state, setState] = useState<State>({ kind: "connecting" });
  const [shell, setShell] = useState<Shell | null>(null);
  const screen = useRef<HTMLDivElement>(null);
  const connection = useRef<Connection | null>(null);

  useEffect(() => {
    const element = screen.current;
    if (element === null) return undefined;
    const style = getComputedStyle(element);
    const terminal = new Terminal({
      scrollback: SCROLLBACK,
      cursorBlink: true,
      fontFamily: style.fontFamily,
      fontSize: Number.parseFloat(style.fontSize) || undefined,
      theme: { background: style.backgroundColor, foreground: style.color },
    });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(element);
    fit.fit();
    terminal.focus();

    const made = new Connection({
      device: device.id,
      shell: opening.shell,
      size: () => ({ columns: terminal.cols, rows: terminal.rows }),
      write: (data, drawn) => {
        terminal.write(data, drawn);
      },
      clear: () => {
        terminal.reset();
      },
      onState: setState,
      onShell: setShell,
    });
    connection.current = made;

    terminal.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown" || !event.ctrlKey || event.altKey || event.metaKey) return true;
      const key = event.key.toLowerCase();
      // Left to the browser, which pastes.
      if (key === "v") return false;
      // Copies what is selected; without that, Ctrl+C interrupts as ever.
      if (key === "c" && (terminal.hasSelection() || event.shiftKey)) {
        event.preventDefault();
        const text = terminal.getSelection();
        terminal.clearSelection();
        if (text !== "") void navigator.clipboard.writeText(text).catch(() => undefined);
        return false;
      }
      return true;
    });
    terminal.onData((text) => {
      made.type(text);
    });
    terminal.onBinary((text) => {
      made.typeBytes(Uint8Array.from(text, (c) => c.charCodeAt(0)));
    });
    terminal.onResize(() => {
      made.resize();
    });
    const observer = new ResizeObserver(() => {
      fit.fit();
    });
    observer.observe(element);
    // Not at once: a development build mounts twice, and one shell is enough.
    const starting = window.setTimeout(() => void made.start(opening.n > 0), 0);
    return () => {
      window.clearTimeout(starting);
      observer.disconnect();
      made.leave();
      terminal.dispose();
    };
  }, [device.id, opening]);

  const open = (next: Shell | null) => {
    connection.current?.disconnect();
    setState({ kind: "connecting" });
    setOpening((o) => ({ n: o.n + 1, shell: next }));
  };

  return (
    <main className={classes.page}>
      <div className={classes.bar}>
        <Title order={1} size="h5">
          {device.name}
        </Title>
        <Text size="sm" c="dimmed">
          {device.company.name}
        </Text>
        <Badge variant="light" color={STATE[state.kind].color} aria-live="polite">
          {STATE[state.kind].label}
        </Badge>
        {(state.kind === "connecting" || state.kind === "reconnecting") && (
          <Loader size="xs" aria-label={STATE[state.kind].label} />
        )}
        {state.kind === "ended" && (
          <Text size="sm" role="alert">
            {state.reason}
          </Text>
        )}
        <div style={{ flex: 1 }} />
        {device.os_family === "windows" ? (
          <Select
            aria-label="Shell"
            size="xs"
            w="11rem"
            allowDeselect={false}
            data={WINDOWS.map((s) => ({ value: s, label: SHELL[s] }))}
            value={shell ?? opening.shell ?? "powershell"}
            onChange={(next) => {
              if (next !== null && next !== shell) open(next);
            }}
          />
        ) : (
          <Text size="sm" c="dimmed">
            {SHELL.login_shell}
          </Text>
        )}
        {state.kind === "ended" ? (
          <Button
            size="xs"
            leftSection={<IconRefresh aria-hidden size="1rem" />}
            onClick={() => {
              open(shell ?? opening.shell);
            }}
          >
            Open Again
          </Button>
        ) : (
          <Button
            size="xs"
            variant="default"
            leftSection={<IconPlugConnectedX aria-hidden size="1rem" />}
            onClick={() => {
              connection.current?.disconnect();
            }}
          >
            Disconnect
          </Button>
        )}
      </div>
      <div ref={screen} className={classes.screen} />
    </main>
  );
}
