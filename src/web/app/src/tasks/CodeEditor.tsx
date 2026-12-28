// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Input } from "@mantine/core";
import { useId, useImperativeHandle, useLayoutEffect, useRef, type KeyboardEvent, type Ref } from "react";
import classes from "./CodeEditor.module.css";

export interface CodeEditorHandle {
  /** Puts text where the cursor is, in place of what is selected. */
  insert: (text: string) => void;
}

interface Props {
  label: string;
  value: string;
  onChange: (value: string) => void;
  readOnly?: boolean;
  error?: string | null;
  /** How tall it is, in lines. */
  lines?: number;
  ref?: Ref<CodeEditorHandle>;
}

/** Types `text` into the field so that undo still works, where a browser can. */
function type(field: HTMLTextAreaElement, text: string, onChange: (value: string) => void) {
  field.focus();
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- nothing else keeps the undo history
  if (typeof document.execCommand === "function" && document.execCommand("insertText", false, text)) {
    return;
  }
  field.setRangeText(text, field.selectionStart, field.selectionEnd, "end");
  onChange(field.value);
}

/**
 * A script, monospaced and with line numbers. Tab indents; after Escape it
 * moves on to the next field, so that the keyboard alone gets out.
 */
export function CodeEditor({
  label,
  value,
  onChange,
  readOnly = false,
  error,
  lines = 20,
  ref,
}: Props) {
  const id = useId();
  const field = useRef<HTMLTextAreaElement>(null);
  const numbers = useRef<HTMLPreElement>(null);
  const leaving = useRef(false);

  useImperativeHandle(ref, () => ({
    insert: (text) => {
      if (field.current !== null) type(field.current, text, onChange);
    },
  }));

  const follow = () => {
    if (numbers.current !== null && field.current !== null) {
      numbers.current.scrollTop = field.current.scrollTop;
    }
  };
  useLayoutEffect(follow, [value]);

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Escape" && !leaving.current) {
      // Not for the dialog around it: a script is not lost that easily.
      event.stopPropagation();
      leaving.current = true;
      return;
    }
    if (event.key === "Tab" && !event.shiftKey && !leaving.current && !readOnly) {
      event.preventDefault();
      type(event.currentTarget, "    ", onChange);
    }
    if (event.key !== "Shift") leaving.current = false;
  };

  const count = value.split("\n").length;
  const height = `calc(${String(lines)} * 1.5em + 2 * var(--mantine-spacing-xs))`;
  return (
    <Input.Wrapper
      id={id}
      label={label}
      description={readOnly ? undefined : "Tab indents. Press Escape, then Tab, to leave the script."}
      error={error}
    >
      <div className={classes.frame} data-error={error == null ? undefined : true}>
        <pre ref={numbers} aria-hidden className={classes.numbers} style={{ height }}>
          {Array.from({ length: count }, (_, i) => i + 1).join("\n")}
        </pre>
        <textarea
          ref={field}
          id={id}
          className={classes.text}
          style={{ height }}
          wrap="off"
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          autoComplete="off"
          readOnly={readOnly}
          aria-invalid={error == null ? undefined : true}
          value={value}
          onChange={(e) => {
            onChange(e.currentTarget.value);
          }}
          onKeyDown={onKeyDown}
          onBlur={() => {
            leaving.current = false;
          }}
          onScroll={follow}
        />
      </div>
    </Input.Wrapper>
  );
}
