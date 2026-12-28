// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { TextInput, type TextInputProps } from "@mantine/core";
import { useRef } from "react";
import { VariableMenu } from "./VariableMenu";
import type { Variables } from "./variables";

/** A value in which `@name@` stands for a variable, chosen from a menu. */
export function ValueInput({
  variables,
  value,
  onValueChange,
  readOnly,
  ...props
}: Omit<TextInputProps, "value" | "onChange"> & {
  variables: Variables;
  value: string;
  onValueChange: (value: string) => void;
}) {
  const field = useRef<HTMLInputElement>(null);
  return (
    <TextInput
      {...props}
      ref={field}
      value={value}
      readOnly={readOnly}
      onChange={(e) => {
        onValueChange(e.currentTarget.value);
      }}
      rightSection={
        readOnly === true ? undefined : (
          <VariableMenu
            compact
            variables={variables}
            label="Insert a variable"
            onPick={(name) => {
              const at = field.current?.selectionStart ?? value.length;
              const to = field.current?.selectionEnd ?? at;
              onValueChange(`${value.slice(0, at)}@${name}@${value.slice(to)}`);
            }}
          />
        )
      }
    />
  );
}
