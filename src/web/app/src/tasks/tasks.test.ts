// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { describe, expect, it, vi } from "vitest";
import { diffLines } from "./diff";
import { branches, copy, duplicate, each, move, newRow, nudge, numbers, type Row } from "./rows";
import { variablesOf } from "./variables";
import { durationText, rowText } from "./words";

vi.mock("../api/client", () => import("../test/apiMock"));

const log = (id: string): Row => ({ ...newRow("log"), id, step: { kind: "log", text: id } });

function iff(id: string, then: Row[], otherwise: Row[] | null = null): Row {
  const row = newRow("if");
  if (row.step.kind !== "if") throw new Error("not an if");
  return { ...row, id, step: { ...row.step, then, otherwise } };
}

/** "a b[c d|e]": the ids, those inside a row in brackets. */
function shape(rows: readonly Row[]): string {
  return rows
    .map((r) => {
      const inner = branches(r).map((b) => shape(b.rows));
      return inner.length === 0 ? r.id : `${r.id}[${inner.join("|")}]`;
    })
    .join(" ");
}

const ROWS = [log("a"), iff("b", [log("c"), log("d")], [log("e")]), log("f")];

describe("The rows of a task", () => {
  it("move within a list, into logic rows and out of them, but not into themselves", () => {
    const top = { row: null, branch: "rows" } as const;
    const then = { row: "b", branch: "then" } as const;
    const otherwise = { row: "b", branch: "otherwise" } as const;
    const moved = (id: string, place: Parameters<typeof move>[2], index: number) => {
      const rows = move(ROWS, id, place, index);
      return rows === null ? null : shape(rows);
    };
    expect(shape(ROWS)).toBe("a b[c d|e] f");
    expect(moved("a", top, 3)).toBe("b[c d|e] f a");
    expect(moved("f", top, 0)).toBe("f a b[c d|e]");
    expect(moved("a", then, 1)).toBe("b[c a d|e] f");
    expect(moved("c", then, 2)).toBe("a b[d c|e] f");
    expect(moved("d", otherwise, 0)).toBe("a b[c|d e] f");
    expect(moved("e", top, 3)).toBe("a b[c d|] f e");
    expect(moved("b", then, 0)).toBeNull();
    expect(moved("a", top, 0)).toBeNull();
    expect(moved("a", top, 1)).toBeNull();
  });

  it("go one place at a time through every list, and back", () => {
    let rows: Row[] = ROWS;
    const seen = [shape(rows)];
    for (;;) {
      const next = nudge(rows, "a", 1);
      if (next === null) break;
      rows = next;
      seen.push(shape(rows));
    }
    expect(seen).toEqual([
      "a b[c d|e] f",
      "b[a c d|e] f",
      "b[c a d|e] f",
      "b[c d a|e] f",
      "b[c d|a e] f",
      "b[c d|e a] f",
      "b[c d|e] a f",
      "b[c d|e] f a",
    ]);
    for (const before of seen.slice(0, -1).reverse()) {
      rows = nudge(rows, "a", -1) ?? [];
      expect(shape(rows)).toBe(before);
    }
    expect(nudge(rows, "a", -1)).toBeNull();
    // A logic row takes what is in it along.
    expect(shape(nudge(ROWS, "b", 1) ?? [])).toBe("a f b[c d|e]");
  });

  it("are numbered from top to bottom, and copies have ids of their own", () => {
    expect([...numbers(ROWS).entries()].map(([id, n]) => `${id}${String(n)}`)).toEqual([
      "a1",
      "b2",
      "c3",
      "d4",
      "e5",
      "f6",
    ]);
    const twice = duplicate(ROWS, "b");
    expect(twice).toHaveLength(4);
    const ids: string[] = [];
    each(twice, (r) => ids.push(r.id));
    expect(new Set(ids).size).toBe(10);
    expect(copy(log("x")).step).toEqual({ kind: "log", text: "x" });
  });

  it("say what they do", () => {
    const row = newRow("if");
    if (row.step.kind !== "if") throw new Error("not an if");
    row.step.condition = {
      join: "any",
      tests: [
        { variable: "free_gb", comparison: "less", value: "10" },
        { variable: "output", comparison: "empty", value: "" },
      ],
    };
    expect(rowText(row)).toBe("If @free_gb@ is less than 10 or @output@ is empty");
    expect(durationText(5400)).toBe("1 hour 30 minutes");
    expect(durationText(1)).toBe("1 second");
  });

  it("know the variables: parameters, what rows and scripts set, and the built-in ones", () => {
    const run = newRow("run_bash");
    if (run.step.kind !== "run") throw new Error("not a run");
    run.step.script = "echo ::outpost set free_gb=1\necho ::outpost set Limit=2";
    run.step.save_output_to = "said";
    const v = variablesOf({
      format: 1,
      parameters: [
        { name: "limit", label: "", kind: "number", default: null, required: true, secret: false },
      ],
      rows: [iff("b", [run])],
    });
    expect(v.parameters.map((x) => x.name)).toEqual(["limit"]);
    expect(v.rows.map((x) => x.name)).toEqual(["said", "free_gb"]);
    expect(v.built_in).toHaveLength(13);
  });
});

describe("Comparing versions", () => {
  const marks = { same: " ", added: "+", removed: "-" };
  const text = (a: string, b: string) =>
    diffLines(a, b)
      .map((l) => marks[l.kind] + l.text)
      .join("");
  it("finds what was added and removed", () => {
    expect(text("a\nb\nc", "a\nb\nc")).toBe(" a b c");
    expect(text("a\nb\nc", "a\nx\nc")).toBe(" a-b+x c");
    expect(text("a\nb\nc\nd\ne", "b\nc\ny\ne\nf")).toBe("-a b c-d+y e+f");
    expect(text("", "a")).toBe("-+a");
  });

  it("puts both texts together again, whatever they are", () => {
    let seed = 7;
    const random = (n: number) => {
      seed = (seed * 48271) % 2147483647;
      return seed % n;
    };
    for (let i = 0; i < 200; i += 1) {
      const some = () => Array.from({ length: random(12) }, () => "abcd"[random(4)]).join("\n");
      const [a, b] = [some(), some()];
      const d = diffLines(a, b);
      const side = (not: string) =>
        d
          .filter((l) => l.kind !== not)
          .map((l) => l.text)
          .join("\n");
      expect(side("added")).toBe(a);
      expect(side("removed")).toBe(b);
    }
  });
});
