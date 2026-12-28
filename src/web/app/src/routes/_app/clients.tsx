// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Button,
  Center,
  Group,
  Loader,
  Pagination,
  Paper,
  Stack,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import { useQuery } from "@tanstack/react-query";
import { IconAlertCircle, IconArchive, IconPlus, IconSearch } from "@tabler/icons-react";
import { createFileRoute, Link } from "@tanstack/react-router";
import { useState } from "react";
import { useAllCompanies, useCan } from "../../auth/guards";
import type { SortState } from "../../components/DataTable";
import { usePageTitle } from "../../components/usePageTitle";
import { ArchiveCompaniesModal } from "../../companies/ArchiveCompaniesModal";
import { CompaniesTable } from "../../companies/CompaniesTable";
import {
  companyPageQueryOptions,
  shortcutsQueryOptions,
  type CompanyView,
  type SortKey,
} from "../../companies/queries";
import { FavoritesIcon, RecentsIcon, ShortcutSection } from "../../companies/Shortcuts";

export const Route = createFileRoute("/_app/clients")({
  staticData: { crumb: "Clients" },
  component: CompaniesPage,
});

const PAGE_SIZE = 50;
const COUNT = new Intl.NumberFormat();

function CompaniesPage() {
  usePageTitle("Companies");
  const mayCreate = useCan("companies.create");
  const hasAll = useAllCompanies();
  const canCreate = mayCreate && hasAll;
  const canArchive = useCan("companies.archive");
  const [search, setSearch] = useState("");
  const [q] = useDebouncedValue(search.trim(), 250);
  const [sort, setSort] = useState<SortState>({ key: "name", direction: "asc" });
  const [page, setPage] = useState(1);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [archiving, setArchiving] = useState<CompanyView[] | null>(null);

  const list = useQuery(
    companyPageQueryOptions({
      q,
      sort: sort.key as SortKey,
      order: sort.direction,
      offset: (page - 1) * PAGE_SIZE,
      limit: PAGE_SIZE,
    }),
  );
  const shortcuts = useQuery(shortcutsQueryOptions);
  const items = list.data?.items ?? [];
  const pages = Math.max(1, Math.ceil((list.data?.matching ?? 0) / PAGE_SIZE));
  const chosen = items.filter((o) => selected.has(o.id));

  /** A new search, sort or page starts with nothing selected. */
  const reset = () => {
    setSelected(new Set());
  };

  return (
    <Stack gap="lg">
      <Group justify="space-between" wrap="nowrap">
        <Title order={1}>Companies</Title>
        {canCreate && (
          <Button component={Link} to="/companies/new" leftSection={<IconPlus aria-hidden size="1rem" />}>
            New
          </Button>
        )}
      </Group>

      {shortcuts.data !== undefined && (
        <>
          <ShortcutSection
            title="Recents"
            icon={<RecentsIcon />}
            companies={shortcuts.data.recents}
            empty="Companies you open or create appear here."
          />
          <ShortcutSection
            title="Favorites"
            icon={<FavoritesIcon />}
            companies={shortcuts.data.favorites}
            empty="Star a company in the list below to keep it here."
          />
        </>
      )}

      <Stack gap="sm">
        <Group gap="md" wrap="nowrap">
          <TextInput
            aria-label="Search companies"
            placeholder="Search by name, type or status"
            leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
            value={search}
            onChange={(e) => {
              setSearch(e.currentTarget.value);
              setPage(1);
              reset();
            }}
            style={{ flex: 1 }}
          />
          {list.data !== undefined && (
            <Text size="sm" fw={600} style={{ whiteSpace: "nowrap" }} aria-live="polite">
              {COUNT.format(list.data.matching)} of {COUNT.format(list.data.total)}
            </Text>
          )}
        </Group>

        {chosen.length > 0 && (
          <Paper withBorder px="md" py="xs">
            <Group justify="space-between">
              <Text size="sm">{chosen.length === 1 ? "1 selected" : `${String(chosen.length)} selected`}</Text>
              <Group gap="xs">
                <Button variant="default" size="xs" onClick={reset}>
                  Clear Selection
                </Button>
                {canArchive && (
                  <Button
                    color="red.8"
                    size="xs"
                    leftSection={<IconArchive aria-hidden size="0.875rem" />}
                    onClick={() => {
                      setArchiving(chosen);
                    }}
                  >
                    Archive
                  </Button>
                )}
              </Group>
            </Group>
          </Paper>
        )}

        {list.isPending && (
          <Center py="xl">
            <Loader size="sm" aria-label="Loading companies" />
          </Center>
        )}
        {list.error !== null && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            The companies could not be loaded. {list.error.message}
          </Alert>
        )}
        {list.data !== undefined && list.data.total === 0 && (
          <Text size="sm" c="dimmed">
            No companies yet.{canCreate ? " Choose New to add the first one." : ""}
          </Text>
        )}
        {list.data !== undefined && list.data.total > 0 && list.data.matching === 0 && (
          <Text size="sm" c="dimmed">
            No companies match &ldquo;{q}&rdquo;.
          </Text>
        )}
        {items.length > 0 && (
          <CompaniesTable
            companies={items}
            sort={sort}
            onSortChange={(next) => {
              setSort(next);
              setPage(1);
              reset();
            }}
            selected={selected}
            onSelectedChange={setSelected}
            onArchive={setArchiving}
          />
        )}
        {pages > 1 && (
          <Group justify="center">
            <Pagination
              total={pages}
              value={page}
              onChange={(p) => {
                setPage(p);
                reset();
              }}
            />
          </Group>
        )}
      </Stack>

      <ArchiveCompaniesModal
        companies={archiving}
        onClose={() => {
          setArchiving(null);
        }}
        onArchived={() => {
          setArchiving(null);
          reset();
        }}
      />
    </Stack>
  );
}
