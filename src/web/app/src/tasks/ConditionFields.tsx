// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Button, Group, SegmentedControl, Select, Stack, Text } from "@mantine/core";
import { IconPlus, IconTrash } from "@tabler/icons-react";
import type { Condition, Test } from "./rows";
import { ValueInput } from "./ValueInput";
import { variableGroups, type Variables } from "./variables";
import { COMPARISON, comparesWithValue } from "./words";

const COMPARISONS = (Object.keys(COMPARISON) as Test["comparison"][]).map((value) => ({
  value,
  label: COMPARISON[value],
}));

/** What must hold: one or more comparisons of a variable with a value. */
export function ConditionFields({
  condition,
  onChange,
  variables,
  readOnly,
}: {
  condition: Condition;
  onChange: (condition: Condition) => void;
  variables: Variables;
  readOnly: boolean;
}) {
  const { tests } = condition;
  const groups = variableGroups(variables).map(({ group, items }) => ({
    group,
    items: items.map((v) => ({ value: v.name, label: v.name })),
  }));
  const known = new Set(groups.flatMap((g) => g.items.map((i) => i.value.toLowerCase())));
  const change = (i: number, by: Partial<Test>) => {
    onChange({ ...condition, tests: tests.map((t, j) => (j === i ? { ...t, ...by } : t)) });
  };
  return (
    <Stack gap="xs">
      {tests.length > 1 && (
        <Group gap="xs">
          <SegmentedControl
            size="xs"
            aria-label="Which must hold"
            disabled={readOnly}
            data={[
              { value: "all", label: "All" },
              { value: "any", label: "Any" },
            ]}
            value={condition.join}
            onChange={(join) => {
              onChange({ ...condition, join });
            }}
          />
          <Text size="sm">of these hold</Text>
        </Group>
      )}
      {tests.map((test, i) => {
        const n = tests.length === 1 ? "" : ` ${String(i + 1)}`;
        return (
          <Group key={i} gap="xs" wrap="nowrap" align="flex-start">
            <Select
              aria-label={`Variable${n}`}
              placeholder="Variable"
              searchable
              allowDeselect={false}
              disabled={readOnly}
              style={{ flex: 2 }}
              data={
                // One that is gone stays shown until another is chosen.
                test.variable === "" || known.has(test.variable.toLowerCase())
                  ? groups
                  : [...groups, { group: "Unknown", items: [test.variable] }]
              }
              value={
                groups
                  .flatMap((g) => g.items)
                  .find((v) => v.value.toLowerCase() === test.variable.toLowerCase())?.value ??
                (test.variable === "" ? null : test.variable)
              }
              onChange={(v) => {
                change(i, { variable: v ?? "" });
              }}
            />
            <Select
              aria-label={`Comparison${n}`}
              allowDeselect={false}
              disabled={readOnly}
              style={{ flex: 2 }}
              data={COMPARISONS}
              value={test.comparison}
              onChange={(v) => {
                if (v === null) return;
                change(i, { comparison: v, ...(comparesWithValue(v) ? {} : { value: "" }) });
              }}
            />
            {comparesWithValue(test.comparison) ? (
              <ValueInput
                aria-label={`Value${n}`}
                placeholder="Value"
                style={{ flex: 3 }}
                variables={variables}
                readOnly={readOnly}
                value={test.value}
                onValueChange={(value) => {
                  change(i, { value });
                }}
              />
            ) : (
              <div style={{ flex: 3 }} />
            )}
            {!readOnly && (
              <ActionIcon
                variant="subtle"
                color="red"
                size="lg"
                aria-label={`Remove condition${n}`}
                disabled={tests.length === 1}
                onClick={() => {
                  onChange({ ...condition, tests: tests.filter((_, j) => j !== i) });
                }}
              >
                <IconTrash aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            )}
          </Group>
        );
      })}
      {!readOnly && (
        <Group>
          <Button
            variant="default"
            size="xs"
            leftSection={<IconPlus aria-hidden size="1rem" />}
            onClick={() => {
              onChange({
                ...condition,
                tests: [...tests, { variable: "", comparison: "equals", value: "" }],
              });
            }}
          >
            Add Condition
          </Button>
        </Group>
      )}
    </Stack>
  );
}
