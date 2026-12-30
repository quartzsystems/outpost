// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Tabs } from "@mantine/core";
import { useEffect, useRef } from "react";
import classes from "./ViewTabs.module.css";

/** The views that are tabs. When they do not fit, they scroll sideways. */
export function ViewTabs({
  tabs,
  value,
  onChange,
}: {
  tabs: readonly { value: string; label: string }[];
  /** Null while a view is shown that is no tab. */
  value: string | null;
  onChange: (view: string) => void;
}) {
  const scroller = useRef<HTMLDivElement>(null);

  // The wheel moves them sideways. React's own handler could not keep the
  // page from scrolling as well.
  useEffect(() => {
    const el = scroller.current;
    if (el === null) return;
    const wheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth || e.deltaY === 0) return;
      e.preventDefault();
      // Some mice count in lines.
      el.scrollLeft += e.deltaMode === WheelEvent.DOM_DELTA_LINE ? e.deltaY * 20 : e.deltaY;
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      el.removeEventListener("wheel", wheel);
    };
  }, []);

  // The chosen one is brought into sight.
  const names = tabs.map((t) => t.value).join(" ");
  useEffect(() => {
    const el = scroller.current;
    const tab = el?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
    if (el === null || tab === null || tab === undefined) return;
    const [box, own] = [el.getBoundingClientRect(), tab.getBoundingClientRect()];
    if (own.left < box.left) el.scrollLeft -= box.left - own.left;
    else if (own.right > box.right) el.scrollLeft += own.right - box.right;
  }, [value, names]);

  return (
    <div ref={scroller} className={classes.scroller}>
      <Tabs
        value={value}
        onChange={(next) => {
          if (next !== null) onChange(next);
        }}
      >
        <Tabs.List aria-label="Views" className={classes.list}>
          {tabs.map((t) => (
            <Tabs.Tab key={t.value} value={t.value} className={classes.tab}>
              {t.label}
            </Tabs.Tab>
          ))}
        </Tabs.List>
      </Tabs>
    </div>
  );
}
