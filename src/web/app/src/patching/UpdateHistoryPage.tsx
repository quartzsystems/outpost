// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Select, Stack, TextInput, Title } from "@mantine/core";
import { useDebouncedCallback } from "@mantine/hooks";
import { IconSearch } from "@tabler/icons-react";
import { getRouteApi } from "@tanstack/react-router";
import { useState } from "react";
import { PlaceFields } from "../components/PlaceFields";
import { between } from "../components/range";
import { RangeFields } from "../components/RangeFields";
import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { HistoryTable } from "./HistoryTable";
import type { UpdateHistorySearch } from "./search";
import { UpdateFields } from "./UpdateFields";

const route = getRouteApi("/_app/update-history");

/** Every install, by filter. What is chosen is in the address. */
export function UpdateHistoryPage() {
  usePageTitle("Update History");
  useDeviceEvents();
  const search = route.useSearch();
  const navigate = route.useNavigate();
  const [text, setText] = useState(search.q ?? "");

  /** Changes the filter, back to the first page. */
  const filter = (change: Partial<UpdateHistorySearch>) => {
    void navigate({
      search: (prev) => ({ ...prev, ...change, page: undefined }),
      replace: true,
    });
  };
  const type = useDebouncedCallback((q: string) => {
    filter({ q: q.trim() === "" ? undefined : q.trim() });
  }, 250);
  const { page = 1, ...chosen } = search;
  const filtered = Object.values(chosen).some((v) => (v as unknown) !== undefined);

  return (
    <Stack gap="md">
      <Title order={1}>Update History</Title>
      <Group gap="sm" align="flex-end">
        <TextInput
          aria-label="Search the history"
          placeholder="Search by KB, title or device"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          w="22rem"
          value={text}
          onChange={(e) => {
            setText(e.currentTarget.value);
            type(e.currentTarget.value);
          }}
        />
        <RangeFields value={search} usual="month" onChange={filter} />
      </Group>
      <Group gap="sm" align="flex-end">
        <Select
          label="Result"
          placeholder="Any"
          w="9rem"
          clearable
          data={[
            { value: "succeeded", label: "Succeeded" },
            { value: "failed", label: "Failed" },
          ]}
          value={search.result ?? null}
          onChange={(v) => {
            filter({ result: v ?? undefined });
          }}
        />
        <PlaceFields value={search} onChange={filter} />
        <UpdateFields value={search} onChange={filter} />
        <Select
          label="Installed By"
          placeholder="Any"
          w="9rem"
          clearable
          data={[
            { value: "policy", label: "Policy" },
            { value: "manual", label: "Manual" },
          ]}
          value={search.by ?? null}
          onChange={(v) => {
            filter({ by: v ?? undefined });
          }}
        />
        {filtered && (
          <Button
            variant="subtle"
            color="gray"
            onClick={() => {
              setText("");
              void navigate({ search: {}, replace: true });
            }}
          >
            Clear
          </Button>
        )}
      </Group>
      <HistoryTable
        filter={{
          q: search.q,
          ...between(search, "month"),
          company_id: search.company,
          site_id: search.site,
          result: search.result,
          classification: search.classification,
          severity: search.severity,
          installed_by: search.by,
        }}
        page={page}
        onPage={(next) => {
          void navigate({ search: (prev) => ({ ...prev, page: next === 1 ? undefined : next }) });
        }}
        none="Nothing was installed that fits."
      />
    </Stack>
  );
}
