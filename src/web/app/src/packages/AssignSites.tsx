// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Checkbox,
  Group,
  Loader,
  Modal,
  ScrollArea,
  Stack,
  Text,
  TextInput,
} from "@mantine/core";
import { IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { SaveError } from "../policies/PolicyFields";
import {
  sitePackagesQueryOptions,
  useAssignPackage,
  type PackageView,
  type SitePackage,
} from "./queries";

/** Gives sites this package; closed while there is none. */
export function AssignSites({ of, onClose }: { of: PackageView | null; onClose: () => void }) {
  return (
    <Modal opened={of !== null} onClose={onClose} title="Assign Sites" centered>
      {of !== null && <Choice of={of} onClose={onClose} />}
    </Modal>
  );
}

function Choice({ of, onClose }: { of: PackageView; onClose: () => void }) {
  const sites = useQuery(sitePackagesQueryOptions());
  const assign = useAssignPackage();
  const [search, setSearch] = useState("");
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  const q = search.trim().toLowerCase();

  // Those that have it already are not offered.
  const byCompany = new Map<string, SitePackage[]>();
  for (const s of sites.data ?? []) {
    if (!s.is_default && s.package.id === of.id) continue;
    if (!`${s.company_name} ${s.site_name}`.toLowerCase().includes(q)) continue;
    byCompany.set(s.company_id, [...(byCompany.get(s.company_id) ?? []), s]);
  }
  const set = (ids: readonly string[], on: boolean) => {
    const next = new Set(chosen);
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setChosen(next);
  };

  return (
    <Stack gap="md">
      <SaveError error={sites.error ?? assign.error} />
      <TextInput
        aria-label="Search sites"
        placeholder="Search by company or site"
        leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
        value={search}
        onChange={(e) => {
          setSearch(e.currentTarget.value);
        }}
        data-autofocus
      />
      {sites.isPending && <Loader size="sm" aria-label="Loading sites" />}
      <ScrollArea.Autosize mah="24rem">
        <Stack gap="sm">
          {[...byCompany.values()].map((of) => {
            const ids = of.map((s) => s.site_id);
            const on = ids.filter((id) => chosen.has(id)).length;
            return (
              <Stack key={of[0]?.company_id} gap="xs">
                <Checkbox
                  label={of[0]?.company_name}
                  fw={500}
                  checked={on === ids.length}
                  indeterminate={on > 0 && on < ids.length}
                  onChange={(e) => {
                    set(ids, e.currentTarget.checked);
                  }}
                />
                {of.map((s) => (
                  <Checkbox
                    key={s.site_id}
                    ml="lg"
                    label={s.site_name}
                    description={s.is_default ? undefined : `Has ${s.package.name}`}
                    checked={chosen.has(s.site_id)}
                    onChange={(e) => {
                      set([s.site_id], e.currentTarget.checked);
                    }}
                  />
                ))}
              </Stack>
            );
          })}
          {sites.data !== undefined && byCompany.size === 0 && (
            <Text size="sm" c="dimmed">
              No other sites.
            </Text>
          )}
        </Stack>
      </ScrollArea.Autosize>
      <Group justify="flex-end" gap="sm">
        <Button variant="default" onClick={onClose}>
          Cancel
        </Button>
        <Button
          disabled={chosen.size === 0}
          loading={assign.isPending}
          onClick={() => {
            assign.mutate({ sites: [...chosen], package: of.id }, { onSuccess: onClose });
          }}
        >
          Assign
        </Button>
      </Group>
    </Stack>
  );
}
