// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useLocalStorage } from "@mantine/hooks";
import { useState, type KeyboardEvent, type PointerEvent } from "react";
import { resizedSidebar, SIDEBAR_COLLAPSED_WIDTH, SIDEBAR_WIDTH } from "./sidebarState";

const KEY_STEP = 16;

/**
 * The sidebar's width and whether it is collapsed, remembered in this browser,
 * and the handlers of the edge that resizes it.
 */
export function useResizableSidebar() {
  const [width, setWidth] = useLocalStorage({
    key: "outpost.sidebar.width",
    defaultValue: SIDEBAR_WIDTH,
    getInitialValueInEffect: false,
  });
  const [collapsed, setCollapsed] = useLocalStorage({
    key: "outpost.sidebar.collapsed",
    defaultValue: false,
    getInitialValueInEffect: false,
  });
  const [resizing, setResizing] = useState(false);
  const shown = collapsed ? SIDEBAR_COLLAPSED_WIDTH : width;

  const resizeTo = (next: number) => {
    const r = resizedSidebar(next);
    setCollapsed(r.collapsed);
    if (r.width !== null) setWidth(r.width);
  };

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const start = shown;
    setResizing(true);
    const move = (e: globalThis.PointerEvent) => {
      resizeTo(start + e.clientX - startX);
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      setResizing(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === "ArrowLeft" ? -KEY_STEP : event.key === "ArrowRight" ? KEY_STEP : 0;
    if (step === 0) return;
    event.preventDefault();
    resizeTo(shown + step);
  };

  const onDoubleClick = () => {
    setCollapsed(false);
    setWidth(SIDEBAR_WIDTH);
  };

  return {
    shown,
    collapsed,
    setCollapsed,
    resizing,
    handle: { onPointerDown, onKeyDown, onDoubleClick, "aria-valuenow": shown },
  };
}
