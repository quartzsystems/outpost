// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// What a run printed: pieces of text by their position in all of it, in
// bytes. They come from the server's store and, while a run is watched, on
// the event stream, where some may come twice.

import { queryOptions, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { api, type Schemas } from "../api/client";
import { queryKeys } from "../api/queryKeys";
import { unwrap } from "../api/unwrap";

export type OutputPiece = Schemas["OutputPiece"];

export interface Piece extends OutputPiece {
  /** Where the next one begins. */
  end: number;
}

export interface Output {
  pieces: readonly Piece[];
  /** How much was printed in all, as far as is known. */
  bytes: number;
  /** It was kept as long as the settings say. */
  removed: boolean;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** `into` with `more`, without what it has already. Both are in order. */
export function merge(into: readonly Piece[], more: readonly OutputPiece[]): Piece[] {
  const out = [...into];
  for (const piece of more) {
    const last = out.at(-1);
    const bytes = encoder.encode(piece.text);
    const end = piece.position + bytes.length;
    if (last === undefined || piece.position >= last.end) {
      out.push({ ...piece, end });
      continue;
    }
    // Rare: something from before the end. Whatever is missing goes in its place.
    let from = piece.position;
    const missing: Piece[] = [];
    const add = (to: number) => {
      if (to <= from) return;
      const text = decoder.decode(bytes.slice(from - piece.position, to - piece.position));
      missing.push({ ...piece, position: from, text, end: to });
    };
    for (const known of out) {
      if (known.end <= from) continue;
      if (known.position >= end) break;
      add(known.position);
      from = Math.max(from, known.end);
    }
    add(end);
    if (missing.length === 0) continue;
    out.push(...missing);
    out.sort((a, b) => a.position - b.position);
  }
  return out;
}

export const outputQueryOptions = (run: string) =>
  queryOptions({
    queryKey: [...queryKeys.runOutput, run],
    queryFn: async ({ client }): Promise<Output> => {
      const answer = unwrap(
        await api.GET("/api/v1/rmm/runs/{id}/output", { params: { path: { id: run } } }),
      );
      // What came on the stream meanwhile may be further along.
      const live = client.getQueryData<Output>([...queryKeys.runOutput, run]);
      return {
        pieces: answer.removed ? [] : merge(merge([], answer.pieces), live?.pieces ?? []),
        bytes: answer.bytes,
        removed: answer.removed,
      };
    },
  });

/** Adds what a watched run printed. */
export function addOutput(
  queryClient: QueryClient,
  run: string,
  pieces: readonly OutputPiece[],
): void {
  queryClient.setQueryData<Output>([...queryKeys.runOutput, run], (output) => {
    const next = merge(output?.pieces ?? [], pieces);
    return {
      pieces: next,
      bytes: Math.max(output?.bytes ?? 0, next.at(-1)?.end ?? 0),
      removed: false,
    };
  });
}

/** The server forgets a watch after 30 seconds. */
const WATCH_EVERY = 20_000;

/**
 * Has what a run prints sent on the event stream while the caller is shown.
 * `started`: how often that has started, from `useDeviceEvents`.
 */
export function useWatchRun(run: string, started: number, live: boolean): void {
  const queryClient = useQueryClient();
  useEffect(() => {
    if (!live || started === 0) return undefined;
    const watch = () =>
      // One that cannot be watched is loaded when it ends all the same.
      api.POST("/api/v1/rmm/runs/watch", { body: { run_ids: [run] } }).catch(() => undefined);
    void watch().then(() =>
      // What was printed before it was watched.
      queryClient.invalidateQueries({ queryKey: [...queryKeys.runOutput, run] }),
    );
    const timer = window.setInterval(() => void watch(), WATCH_EVERY);
    return () => {
      window.clearInterval(timer);
      void queryClient.invalidateQueries({ queryKey: [...queryKeys.runOutput, run] });
    };
  }, [queryClient, run, started, live]);
}

/** Control sequences, such as those for colors, which mean nothing here. */
// eslint-disable-next-line no-control-regex -- they begin with one
const ESCAPES = /\u001b(?:\[[0-?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\)?|[@-Z\\^_])/g;

const plain = (text: string) => text.replace(ESCAPES, "").replace(/\r\n?/g, "\n");

export type Block =
  /** Consecutive lines of one row; its id is empty but for a Script Editor task. */
  | { kind: "text"; row: string; text: string }
  /** So many bytes were left out here. */
  | { kind: "gap"; bytes: number };

/** The output as it is shown. */
export function blocks(output: Output): Block[] {
  const out: Block[] = [];
  let end = 0;
  for (const piece of output.pieces) {
    if (piece.position > end) out.push({ kind: "gap", bytes: piece.position - end });
    const last = out.at(-1);
    if (last?.kind === "text" && last.row === piece.row_id) last.text += piece.text;
    else out.push({ kind: "text", row: piece.row_id, text: piece.text });
    end = piece.end;
  }
  if (output.bytes > end) out.push({ kind: "gap", bytes: output.bytes - end });
  return out.map((b) => (b.kind === "text" ? { ...b, text: plain(b.text) } : b));
}

const SIZES = ["bytes", "KB", "MB", "GB", "TB"];

/** "1.4 MB". */
export function sizeText(bytes: number): string {
  let n = bytes;
  let unit = 0;
  while (n >= 1024 && unit < SIZES.length - 1) {
    n /= 1024;
    unit += 1;
  }
  return `${unit === 0 || n >= 100 ? String(Math.round(n)) : n.toFixed(1)} ${SIZES[unit] ?? ""}`;
}

export const gapText = (bytes: number) => `… ${sizeText(bytes)} left out …`;

/** All of it as one text, to copy and download. */
export const outputText = (output: Output) =>
  blocks(output)
    .map((b) => (b.kind === "gap" ? `\n${gapText(b.bytes)}\n` : b.text))
    .join("");
