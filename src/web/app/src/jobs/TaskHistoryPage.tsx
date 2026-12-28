// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, SegmentedControl, Select, Stack, TextInput, Title } from "@mantine/core";
import { useDebouncedCallback } from "@mantine/hooks";
import { IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { getRouteApi } from "@tanstack/react-router";
import { useState } from "react";
import { companiesQueryOptions } from "../admin/companiesQuery";
import { sitesQueryOptions } from "../companies/sitesQueries";
import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { tasksQueryOptions } from "../tasks/queries";
import { KIND, KINDS } from "../tasks/words";
import { LAST, RANGES, type HistorySearch } from "./historySearch";
import { JobList } from "./JobList";
import { jobStartersQueryOptions, type JobFilter } from "./queries";

const route = getRouteApi("/_app/task-history/");

/** A local date and time from the address, as the server takes it. */
function instant(local: string | undefined): string | undefined {
  if (local === undefined) return undefined;
  const at = new Date(local);
  return Number.isNaN(at.getTime()) ? undefined : at.toISOString();
}

function filterOf(s: HistorySearch): Omit<JobFilter, "offset" | "limit"> {
  const range = s.range ?? "day";
  return {
    q: s.q,
    ...(range === "custom"
      ? { from: instant(s.from), to: instant(s.to) }
      : { last: LAST[range] }),
    task_id: s.task,
    user_id: s.by,
    scheduled: s.start === undefined ? undefined : s.start === "scheduled",
    company_id: s.company,
    site_id: s.site,
    result: s.result,
    kind: s.kind,
  };
}

/** Every job, by filter. What is chosen is in the address. */
export function TaskHistoryPage() {
  usePageTitle("Task History");
  useDeviceEvents();
  const search = route.useSearch();
  const navigate = route.useNavigate();
  const [text, setText] = useState(search.q ?? "");
  const tasks = useQuery(tasksQueryOptions);
  const starters = useQuery(jobStartersQueryOptions);
  const companies = useQuery(companiesQueryOptions);
  const sites = useQuery({
    ...sitesQueryOptions(search.company ?? ""),
    enabled: search.company !== undefined,
  });

  /** Changes the filter, back to the first page. */
  const filter = (change: Partial<HistorySearch>) => {
    void navigate({
      search: (prev) => ({ ...prev, ...change, page: undefined }),
      replace: true,
    });
  };
  const type = useDebouncedCallback((q: string) => {
    filter({ q: q.trim() === "" ? undefined : q.trim() });
  }, 250);
  const range = search.range ?? "day";
  const { page = 1, ...chosen } = search;
  const filtered = Object.values(chosen).some((v) => (v as unknown) !== undefined);

  return (
    <Stack gap="md">
      <Title order={1}>Task History</Title>
      <Group gap="sm" align="flex-end">
        <TextInput
          aria-label="Search the history"
          placeholder="Search by task, who or device"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          w="22rem"
          value={text}
          onChange={(e) => {
            setText(e.currentTarget.value);
            type(e.currentTarget.value);
          }}
        />
        <SegmentedControl
          aria-label="Time range"
          data={RANGES.map((r) => ({ ...r }))}
          value={range}
          onChange={(next) => {
            filter({
              range: next === "day" ? undefined : next,
              ...(next === "custom" ? {} : { from: undefined, to: undefined }),
            });
          }}
        />
        {range === "custom" && (
          <>
            <TextInput
              type="datetime-local"
              label="From"
              value={search.from ?? ""}
              onChange={(e) => {
                filter({ from: e.currentTarget.value === "" ? undefined : e.currentTarget.value });
              }}
            />
            <TextInput
              type="datetime-local"
              label="To"
              value={search.to ?? ""}
              onChange={(e) => {
                filter({ to: e.currentTarget.value === "" ? undefined : e.currentTarget.value });
              }}
            />
          </>
        )}
      </Group>
      <Group gap="sm" align="flex-end">
        <Select
          label="Task"
          placeholder="All"
          w="14rem"
          searchable
          clearable
          data={(tasks.data ?? []).map((t) => ({ value: t.id, label: t.name }))}
          value={search.task ?? null}
          onChange={(v) => {
            filter({ task: v ?? undefined });
          }}
        />
        <Select
          label="Started By"
          placeholder="Everyone"
          w="12rem"
          searchable
          clearable
          data={(starters.data ?? []).map((u) => ({ value: u.id, label: u.name }))}
          value={search.by ?? null}
          onChange={(v) => {
            filter({ by: v ?? undefined });
          }}
        />
        <Select
          label="Start"
          placeholder="Any"
          w="9rem"
          clearable
          data={[
            { value: "manual", label: "By hand" },
            { value: "scheduled", label: "Scheduled" },
          ]}
          value={search.start ?? null}
          onChange={(v) => {
            filter({ start: v ?? undefined });
          }}
        />
        <Select
          label="Company"
          placeholder="All"
          w="13rem"
          searchable
          clearable
          data={(companies.data ?? []).map((c) => ({ value: c.id, label: c.name }))}
          value={search.company ?? null}
          onChange={(v) => {
            filter({ company: v ?? undefined, site: undefined });
          }}
        />
        <Select
          label="Site"
          placeholder={search.company === undefined ? "Company first" : "All"}
          w="11rem"
          searchable
          clearable
          disabled={search.company === undefined}
          data={(sites.data ?? []).map((s) => ({ value: s.id, label: s.name }))}
          value={search.site ?? null}
          onChange={(v) => {
            filter({ site: v ?? undefined });
          }}
        />
        <Select
          label="Result"
          placeholder="Any"
          w="11rem"
          clearable
          data={[
            { value: "any_failed", label: "Any failed" },
            { value: "all_succeeded", label: "All succeeded" },
            { value: "unfinished", label: "Still running" },
          ]}
          value={search.result ?? null}
          onChange={(v) => {
            filter({ result: v ?? undefined });
          }}
        />
        <Select
          label="Kind"
          placeholder="Any"
          w="10rem"
          clearable
          data={KINDS.map((k) => ({ value: k, label: KIND[k] }))}
          value={search.kind ?? null}
          onChange={(v) => {
            filter({ kind: v ?? undefined });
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
      <JobList
        id="task-history"
        filter={filterOf(search)}
        page={page}
        onPage={(next) => {
          void navigate({ search: (prev) => ({ ...prev, page: next === 1 ? undefined : next }) });
        }}
        none="Nothing ran that fits."
      />
    </Stack>
  );
}
