// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Code } from "@mantine/core";
import { Fragment } from "react";

/** Text in which `@name@` stands out. */
export function VariableText({ children }: { children: string }) {
  return children
    .split(/(@[A-Za-z_][A-Za-z0-9_]*@)/)
    .map((part, i) =>
      i % 2 === 1 ? <Code key={i}>{part}</Code> : <Fragment key={i}>{part}</Fragment>,
    );
}
