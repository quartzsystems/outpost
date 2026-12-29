// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetApi } from "../test/apiMock";
import { ADA, renderApp, signIn } from "../test/render";
import {
  resizedSidebar,
  SIDEBAR_COLLAPSED_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_WIDTH,
} from "./sidebarState";

vi.mock("../api/client", () => import("../test/apiMock"));

beforeEach(() => {
  resetApi();
  localStorage.clear();
  signIn(ADA);
});

async function sidebar() {
  renderApp("/dashboard");
  return within(await screen.findByRole("navigation", { name: "Sidebar" }));
}

describe("Sidebar", () => {
  it("collapses to icons, and back", async () => {
    const user = userEvent.setup();
    const nav = await sidebar();
    expect(await nav.findByText("Updates")).toBeTruthy();

    await user.click(nav.getByRole("button", { name: "Collapse sidebar" }));
    // Names move to the links' labels (and tooltips).
    expect(nav.queryByText("Updates")).toBeNull();
    expect(nav.getByRole("link", { name: "Updates" })).toBeTruthy();
    expect(
      nav
        .getByRole("separator", { name: "Resize sidebar" })
        .getAttribute("aria-valuenow"),
    ).toBe(String(SIDEBAR_COLLAPSED_WIDTH));
    expect(localStorage.getItem("outpost.sidebar.collapsed")).toBe("true");

    await user.click(nav.getByRole("button", { name: "Expand sidebar" }));
    expect(nav.getByText("Updates")).toBeTruthy();
  });

  it("resizes from its edge, and double-click puts it back", async () => {
    const nav = await sidebar();
    const edge = nav.getByRole("separator", { name: "Resize sidebar" });
    fireEvent.keyDown(edge, { key: "ArrowRight" });
    expect(edge.getAttribute("aria-valuenow")).toBe(String(SIDEBAR_WIDTH + 16));
    expect(localStorage.getItem("outpost.sidebar.width")).toBe(
      String(SIDEBAR_WIDTH + 16),
    );
    fireEvent.doubleClick(edge);
    expect(edge.getAttribute("aria-valuenow")).toBe(String(SIDEBAR_WIDTH));
  });

  it("collapses when dragged narrow, and keeps within bounds", () => {
    expect(resizedSidebar(80)).toEqual({ collapsed: true, width: null });
    expect(resizedSidebar(150)).toEqual({ collapsed: false, width: 180 });
    expect(resizedSidebar(300.4)).toEqual({ collapsed: false, width: 300 });
    expect(resizedSidebar(2000)).toEqual({
      collapsed: false,
      width: SIDEBAR_MAX_WIDTH,
    });
  });
});
