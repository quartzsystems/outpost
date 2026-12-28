// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { describe, expect, it, vi } from "vitest";
import { scheduleText, zoneText } from "../schedules/words";
import { blocks, merge, outputText, sizeText } from "./output";
import { summaryText, tookText } from "./words";

vi.mock("../api/client", () => import("../test/apiMock"));

const piece = (position: number, text: string, row_id = "") => ({ position, text, row_id });
const text = (pieces: ReturnType<typeof merge>) =>
  pieces.map((p) => `${String(p.position)}:${p.text}`).join("|");

describe("A run's output", () => {
  it("is put together by position, whatever comes twice, late or in part", () => {
    const first = merge([], [piece(0, "one\n"), piece(4, "two\n")]);
    expect(text(merge(first, [piece(0, "one\n"), piece(8, "three\n")]))).toBe(
      "0:one\n|4:two\n|8:three\n",
    );
    expect(text(merge(first, [piece(2, "e\ntwo\nthree")]))).toBe("0:one\n|4:two\n|8:three");
    // Something was missing, and comes later.
    const gap = merge(first, [piece(12, "end")]);
    expect(text(merge(gap, [piece(8, "mid\n")]))).toBe("0:one\n|4:two\n|8:mid\n|12:end");
    // Positions count bytes, not characters.
    const umlaut = merge([], [piece(0, "ä")]);
    expect(text(merge(umlaut, [piece(0, "äb")]))).toBe("0:ä|2:b");
  });

  it("says what was left out, and shows no control sequences", () => {
    const output = {
      pieces: merge([], [piece(0, "\u001b[31mred\u001b[0m\r\n", "a"), piece(2064, "end", "b")]),
      bytes: 2067,
      removed: false,
    };
    expect(blocks(output)).toEqual([
      { kind: "text", row: "a", text: "red\n" },
      { kind: "gap", bytes: 2050 },
      { kind: "text", row: "b", text: "end" },
    ]);
    expect(outputText(output)).toBe("red\n\n… 2.0 KB left out …\nend");
    expect(sizeText(3)).toBe("3 bytes");
  });
});

describe("Words", () => {
  it("say where a task will run", () => {
    const s = { runs: 14, offline: 3, other_system: 2, scripts_off: 1 };
    expect(summaryText(s, true, "Windows")).toBe(
      "Runs on 14 devices. 3 are offline and will run when they return. 2 are skipped: not Windows. 1 is skipped: its policy has Scripts off.",
    );
    expect(summaryText({ ...s, other_system: 0, scripts_off: 0 }, false, "Windows")).toBe(
      "Runs on 11 devices. 3 are offline and will not run.",
    );
  });

  it("say how long something took", () => {
    const from = "2026-01-01T00:00:00Z";
    expect(tookText(from, "2026-01-01T00:00:00.400Z")).toBe("0.4 s");
    expect(tookText(from, "2026-01-01T00:02:05Z")).toBe("2 min 5 s");
    expect(tookText(from, "2026-01-01T03:00:00Z")).toBe("3 h");
    expect(tookText(null, null)).toBeNull();
  });

  it("say when something is scheduled", () => {
    const zone = "America/New_York";
    expect(zoneText(zone)).toBe("Eastern");
    expect(zoneText("UTC")).toBe("UTC");
    expect(scheduleText({ kind: "daily", time: "02:00" }, zone)).toBe(
      "Every day at 02:00 Eastern",
    );
    expect(
      scheduleText({ kind: "weekly", days: ["friday", "monday"], time: "18:30" }, zone),
    ).toBe("Every Monday and Friday at 18:30 Eastern");
    expect(scheduleText({ kind: "monthly", day: 22, time: "00:15" }, "UTC")).toBe(
      "Every month on the 22nd at 00:15 UTC",
    );
    expect(scheduleText({ kind: "every", every: 15, unit: "minutes" }, zone)).toBe(
      "Every 15 minutes",
    );
    expect(scheduleText({ kind: "once", at: "2026-03-01T02:00" }, "UTC")).toMatch(
      /^Once on .*2026.* at 02:00 UTC$/,
    );
  });
});
