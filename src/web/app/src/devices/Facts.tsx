// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Paper, Table, Title } from "@mantine/core";
import type { ReactNode } from "react";

export type FactRow = [string, ReactNode];

/** Names and values; a dash for what is not known. */
export function FactRows({ rows }: { rows: FactRow[] }) {
  return (
    <Table layout="fixed" withRowBorders={false} verticalSpacing={6} horizontalSpacing={0}>
      <Table.Tbody>
        {rows.map(([name, value]) => (
          <Table.Tr key={name}>
            <Table.Th w="9rem" fw={400} c="dimmed" style={{ verticalAlign: "top" }}>
              {name}
            </Table.Th>
            <Table.Td style={{ overflowWrap: "anywhere" }}>
              {value === null || value === "" ? "—" : value}
            </Table.Td>
          </Table.Tr>
        ))}
      </Table.Tbody>
    </Table>
  );
}

/** A panel of names and values. */
export function Facts({ title, rows }: { title: string; rows: FactRow[] }) {
  return (
    <Paper withBorder p="md" component="section" aria-label={title}>
      <Title order={2} size="h4" mb="xs">
        {title}
      </Title>
      <FactRows rows={rows} />
    </Paper>
  );
}
