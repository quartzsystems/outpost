// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Select } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { companiesQueryOptions } from "../admin/companiesQuery";
import { sitesQueryOptions } from "../companies/sitesQueries";

interface Place {
  company?: string;
  site?: string;
}

/** Filters a list by company and by one of its sites. */
export function PlaceFields({
  value,
  company: fixed,
  onChange,
}: {
  value: Place;
  /** The list is of this company already. */
  company?: string;
  onChange: (change: Place) => void;
}) {
  const company = fixed ?? value.company;
  const companies = useQuery({ ...companiesQueryOptions, enabled: fixed === undefined });
  const sites = useQuery({
    ...sitesQueryOptions(company ?? ""),
    enabled: company !== undefined,
  });
  return (
    <>
      {fixed === undefined && (
        <Select
          label="Company"
          placeholder="All"
          w="13rem"
          searchable
          clearable
          data={(companies.data ?? []).map((c) => ({ value: c.id, label: c.name }))}
          value={value.company ?? null}
          onChange={(v) => {
            onChange({ company: v ?? undefined, site: undefined });
          }}
        />
      )}
      <Select
        label="Site"
        placeholder={company === undefined ? "Company first" : "All"}
        w="11rem"
        searchable
        clearable
        disabled={company === undefined}
        data={(sites.data ?? []).map((s) => ({ value: s.id, label: s.name }))}
        value={value.site ?? null}
        onChange={(v) => {
          onChange({ site: v ?? undefined });
        }}
      />
    </>
  );
}
