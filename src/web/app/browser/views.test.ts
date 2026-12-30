// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { Page } from "playwright-core";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { BUILT_IN } from "../src/devices/views";
import { device } from "../src/test/devices";
import { ADA, sessionFor } from "../src/test/render";
import { startApp, type Answers, type AppInBrowser } from "./app";

let app: AppInBrowser;
beforeAll(async () => {
  app = await startApp();
});
afterAll(async () => {
  await app.close();
});

const answers = (views: number): Answers => ({
  "GET /api/v1/me": sessionFor(ADA),
  "GET /api/v1/rmm/devices": {
    items: [device(1, "web-1"), device(2, "web-2")],
    extras: [],
    matching: 2,
    total: 2,
  },
  "GET /api/v1/rmm/groups": { items: [] },
  "GET /api/v1/rmm/device-views": {
    items: Array.from({ length: views }, (_, i) => ({
      ...BUILT_IN.general,
      id: `view-${String(i + 1)}`,
      name: `A view of mine ${String(i + 1)}`,
      starred: true,
    })),
  },
});

/** The box the tabs scroll in. */
const scroller = (page: Page) => page.getByRole("tablist", { name: "Views" }).locator("xpath=../..");

const state = (page: Page) =>
  scroller(page).evaluate((el) => ({
    overflows: el.scrollWidth > el.clientWidth,
    left: el.scrollLeft,
    // What the bar takes of its height, and its color.
    bar: (el as HTMLElement).offsetHeight - el.clientHeight,
    color: getComputedStyle(el).scrollbarColor.split(")")[0] ?? "",
  }));
const CLEAR = "rgba(0, 0, 0, 0";

describe("The tabs of views", () => {
  it("have no scrollbar while they fit", async () => {
    const page = await app.open("/devices", answers(1));
    await page.getByRole("tab", { name: "A view of mine 1" }).waitFor();
    expect(await state(page)).toMatchObject({ overflows: false, bar: 0 });
    await page.close();
  });

  it("scroll sideways when they do not, with the bar only under the pointer", async () => {
    const page = await app.open("/devices", answers(20));
    await page.getByRole("tab", { name: "A view of mine 20" }).waitFor();
    await page.mouse.move(5, 5);
    const before = await state(page);
    expect(before).toMatchObject({ overflows: true, left: 0, color: CLEAR });
    expect(before.bar).toBeGreaterThan(0);

    await scroller(page).hover({ position: { x: 40, y: 10 } });
    expect((await state(page)).color).not.toBe(CLEAR);

    // The wheel moves the tabs and not the page.
    await page.mouse.wheel(0, 300);
    await expect.poll(async () => (await state(page)).left).toBeGreaterThan(100);
    expect(await page.evaluate(() => window.scrollY)).toBe(0);

    await page.mouse.move(5, 5);
    expect((await state(page)).color).toBe(CLEAR);

    // The row and the page stay as wide as the window, with the button in sight.
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth),
    ).toBe(true);
    const button = await page.getByRole("button", { name: "Views", exact: true }).boundingBox();
    expect((button?.x ?? 0) + (button?.width ?? 0)).toBeLessThanOrEqual(1280);
    await page.close();
  });

  it("bring the chosen one into sight", async () => {
    const page = await app.open("/devices?view=view-18", answers(20));
    const tab = page.getByRole("tab", { name: "A view of mine 18", exact: true });
    await tab.waitFor();
    await expect.poll(async () => (await state(page)).left).toBeGreaterThan(0);
    const [own, box] = [await tab.boundingBox(), await scroller(page).boundingBox()];
    if (own === null || box === null) throw new Error("not shown");
    expect(own.x).toBeGreaterThanOrEqual(box.x - 1);
    expect(own.x + own.width).toBeLessThanOrEqual(box.x + box.width + 1);
    await page.close();
  });
});
