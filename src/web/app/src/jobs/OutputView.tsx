// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useDeferredValue, useLayoutEffect, useMemo, useRef } from "react";
import { blocks, gapText, type Output } from "./output";
import classes from "./OutputView.module.css";
import type { RowWords } from "./RowResults";

/** This close to the end, in pixels, counts as being there. */
const NEAR = 40;

const lineCount = (text: string) => text.replace(/\n$/, "").split("\n").length;

/**
 * What a run printed. Shown at its end it follows it; scrolled up it stays.
 * With `rows`, every line is marked with the number of the row it came from.
 */
export function OutputView({
  output,
  rows,
}: {
  output: Output;
  rows: ReadonlyMap<string, RowWords> | null;
}) {
  const frame = useRef<HTMLDivElement>(null);
  const atEnd = useRef(true);
  // Behind while a lot is printed at once, rather than holding up the page.
  const shown = useDeferredValue(output);
  const parts = useMemo(() => blocks(shown), [shown]);
  useLayoutEffect(() => {
    if (atEnd.current && frame.current !== null) {
      frame.current.scrollTop = frame.current.scrollHeight;
    }
  }, [parts]);
  return (
    <div
      ref={frame}
      className={classes.frame}
      role="log"
      aria-label="Output"
      aria-live="off"
      tabIndex={0}
      onScroll={(e) => {
        const { scrollTop, scrollHeight, clientHeight } = e.currentTarget;
        atEnd.current = scrollHeight - scrollTop - clientHeight < NEAR;
      }}
    >
      {parts.map((b, i) => {
        if (b.kind === "gap") {
          return (
            <div key={i} className={classes.gap}>
              {gapText(b.bytes)}
            </div>
          );
        }
        const row = rows?.get(b.row);
        const mark = row === undefined ? "" : String(row.number);
        return (
          <div key={i} className={classes.block}>
            {rows !== null && (
              <pre className={classes.rows} aria-hidden title={row?.title}>
                {Array.from({ length: lineCount(b.text) }, () => mark).join("\n")}
              </pre>
            )}
            <pre className={classes.text}>{b.text}</pre>
          </div>
        );
      })}
    </div>
  );
}
