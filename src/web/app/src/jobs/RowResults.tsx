// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Badge, Group, Stack, Text } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { taskVersionQueryOptions } from "../tasks/queries";
import { each, numbers } from "../tasks/rows";
import { rowTitle } from "../tasks/words";
import { VariableText } from "../tasks/VariableText";
import type { RunRow } from "./queries";

const RESULT = {
  succeeded: { label: "Succeeded", color: "teal" },
  failed: { label: "Failed", color: "red" },
  skipped: { label: "Skipped", color: "gray" },
} as const;

export interface RowWords {
  number: number;
  title: string;
}

/** The rows of the version that ran, by id: what they are called, and their numbers. */
export function useRowWords(task: string, version: number, editor: boolean): Map<string, RowWords> {
  const { data } = useQuery({ ...taskVersionQueryOptions(task, version), enabled: editor });
  const out = new Map<string, RowWords>();
  if (data?.content.kind !== "editor") return out;
  const { rows } = data.content.document;
  const by = numbers(rows);
  each(rows, (row) => out.set(row.id, { number: by.get(row.id) ?? 0, title: rowTitle(row) }));
  return out;
}

/** How each row of a Script Editor task went. */
export function RowResults({
  rows,
  words,
}: {
  rows: readonly RunRow[];
  words: ReadonlyMap<string, RowWords>;
}) {
  if (rows.length === 0) {
    return (
      <Text size="sm" c="dimmed">
        No row has run.
      </Text>
    );
  }
  return (
    <Stack gap={4} component="ol" m={0} p={0} style={{ listStyle: "none" }} aria-label="Rows">
      {rows.map((r) => {
        const row = words.get(r.row_id);
        const notes = [
          ...(r.rounds > 1 ? [`${String(r.rounds)} rounds`] : []),
          ...(r.tries > 1 ? [`${String(r.tries)} tries`] : []),
          ...(r.exit_code === null || r.exit_code === 0
            ? []
            : [`exit code ${String(r.exit_code)}`]),
        ];
        return (
          <Group key={r.row_id} component="li" gap="sm" wrap="nowrap">
            <Text size="sm" c="dimmed" w="2rem" ta="right" style={{ flex: "none" }}>
              {row?.number}
            </Text>
            <Badge
              variant="light"
              size="sm"
              color={RESULT[r.result].color}
              w="6.5rem"
              style={{ flex: "none" }}
            >
              {RESULT[r.result].label}
            </Badge>
            <Text size="sm" component="div" truncate title={row?.title}>
              <VariableText>{row?.title ?? "A row"}</VariableText>
              {notes.length > 0 && (
                <Text span size="sm" c="dimmed">
                  {" "}
                  ({notes.join(", ")})
                </Text>
              )}
            </Text>
          </Group>
        );
      })}
    </Stack>
  );
}
