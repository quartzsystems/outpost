// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

export interface DiffLine {
  kind: "same" | "added" | "removed";
  text: string;
}

/** Beyond this many changes the rest counts as replaced as a whole. */
const MAX_CHANGES = 1000;

/** What changed from one text to another, line by line, as few lines as can be. */
export function diffLines(before: string, after: string): DiffLine[] {
  const a = before.split("\n");
  const b = after.split("\n");
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
  let end = 0;
  while (
    end < a.length - start &&
    end < b.length - start &&
    a[a.length - 1 - end] === b[b.length - 1 - end]
  ) {
    end += 1;
  }
  const line =
    (kind: DiffLine["kind"]) =>
    (text: string): DiffLine => ({ kind, text });
  return [
    ...a.slice(0, start).map(line("same")),
    ...middle(a.slice(start, a.length - end), b.slice(start, b.length - end)),
    ...a.slice(a.length - end).map(line("same")),
  ];
}

/** Myers' algorithm: the furthest each diagonal gets with one more change. */
function middle(a: readonly string[], b: readonly string[]): DiffLine[] {
  const replaced = [
    ...a.map((text): DiffLine => ({ kind: "removed", text })),
    ...b.map((text): DiffLine => ({ kind: "added", text })),
  ];
  if (a.length === 0 || b.length === 0) return replaced;
  const reached = new Map<number, number>([[1, 0]]);
  const trace: Map<number, number>[] = [];
  const down = (at: Map<number, number>, k: number, d: number) =>
    k === -d || (k !== d && (at.get(k - 1) ?? -1) < (at.get(k + 1) ?? -1));
  for (let d = 0; d <= Math.min(a.length + b.length, MAX_CHANGES); d += 1) {
    trace.push(new Map(reached));
    for (let k = -d; k <= d; k += 2) {
      let x = down(reached, k, d) ? (reached.get(k + 1) ?? 0) : (reached.get(k - 1) ?? 0) + 1;
      while (x < a.length && x - k < b.length && a[x] === b[x - k]) x += 1;
      reached.set(k, x);
      if (x < a.length || x - k < b.length) continue;
      // There: back along the way that led here.
      const out: DiffLine[] = [];
      let [atX, atY] = [a.length, b.length];
      for (let e = d; e >= 0; e -= 1) {
        const before = trace[e] ?? reached;
        const diagonal = atX - atY;
        const from = down(before, diagonal, e) ? diagonal + 1 : diagonal - 1;
        const fromX = before.get(from) ?? 0;
        const fromY = fromX - from;
        while (atX > fromX && atY > fromY && atX > 0 && atY > 0) {
          atX -= 1;
          atY -= 1;
          out.push({ kind: "same", text: a[atX] ?? "" });
        }
        if (e > 0) {
          out.push(
            atX === fromX
              ? { kind: "added", text: b[fromY] ?? "" }
              : { kind: "removed", text: a[fromX] ?? "" },
          );
        }
        [atX, atY] = [fromX, fromY];
      }
      return out.reverse();
    }
  }
  return replaced;
}
