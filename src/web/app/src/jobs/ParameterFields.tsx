// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { PasswordInput, Select, Stack, TextInput } from "@mantine/core";
import type { TaskContent, TaskParameter } from "../tasks/queries";
import type { ParameterInput } from "./queries";

/** What is entered, by the parameter's name; one not in it was not touched. */
export type ParameterValues = Readonly<Record<string, string>>;

export const parametersOf = (content: TaskContent | undefined): readonly TaskParameter[] =>
  content?.kind === "editor" ? content.document.parameters : [];

const shown = (p: TaskParameter, values: ParameterValues) =>
  values[p.name] ?? p.default?.value ?? "";

/** What is wrong with a value, if anything; the server checks again. */
export function parameterProblem(
  p: TaskParameter,
  values: ParameterValues,
  /** Whether a secret that is left empty stays as it was. */
  kept: boolean,
): string | null {
  const value = shown(p, values).trim();
  if (value === "") return p.required && !(kept && p.secret) ? "Enter a value." : null;
  return p.kind === "number" && !Number.isFinite(Number(value)) ? "Enter a number." : null;
}

/** The values to send. */
export function parameterInputs(
  parameters: readonly TaskParameter[],
  values: ParameterValues,
  kept: boolean,
): ParameterInput[] {
  return parameters
    .map((p) => ({ name: p.name, value: shown(p, values), secret: p.secret }))
    .filter((p) => !(p.secret && kept && p.value === ""))
    .map(({ name, value }) => ({ name, value }));
}

/** A field for each parameter of a task. */
export function ParameterFields({
  parameters,
  values,
  onChange,
  showProblems,
  kept = false,
  disabled = false,
}: {
  parameters: readonly TaskParameter[];
  values: ParameterValues;
  onChange: (values: ParameterValues) => void;
  showProblems: boolean;
  kept?: boolean;
  disabled?: boolean;
}) {
  return (
    <Stack gap="sm">
      {parameters.map((p) => {
        const common = {
          label: p.label === "" ? p.name : p.label,
          required: p.required && !(kept && p.secret),
          disabled,
          error: showProblems ? parameterProblem(p, values, kept) : null,
        };
        const set = (value: string) => {
          onChange({ ...values, [p.name]: value });
        };
        if (p.kind === "yes_no") {
          return (
            <Select
              key={p.name}
              {...common}
              clearable={!p.required}
              data={[
                { value: "yes", label: "Yes" },
                { value: "no", label: "No" },
              ]}
              value={shown(p, values) === "" ? null : shown(p, values)}
              onChange={(v) => {
                set(v ?? "");
              }}
            />
          );
        }
        const input = {
          ...common,
          autoComplete: "off",
          value: shown(p, values),
          onChange: (e: { currentTarget: { value: string } }) => {
            set(e.currentTarget.value);
          },
        };
        return p.secret ? (
          <PasswordInput
            key={p.name}
            {...input}
            autoComplete="new-password"
            placeholder={kept ? "Unchanged" : undefined}
          />
        ) : (
          <TextInput
            key={p.name}
            {...input}
            inputMode={p.kind === "number" ? "decimal" : undefined}
          />
        );
      })}
    </Stack>
  );
}
