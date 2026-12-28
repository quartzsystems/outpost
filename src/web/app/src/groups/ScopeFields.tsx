// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Select, Stack } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { companiesQueryOptions } from "../admin/companiesQuery";
import { useAllCompanies } from "../auth/guards";
import { sitePackagesQueryOptions } from "../packages/queries";
import type { GroupScope } from "./queries";
import { GROUP_SCOPE } from "./words";

/** A scope, of which the company or site may still be missing. */
export interface ScopeValue {
  kind: GroupScope["kind"];
  company: string | null;
  site: string | null;
}

export const scopeValue = (scope: GroupScope): ScopeValue => ({
  kind: scope.kind,
  company: scope.kind === "company" ? scope.company_id : null,
  site: scope.kind === "site" ? scope.site_id : null,
});

/** The scope, or null while its company or site is still to be chosen. */
export function scopeOf(v: ScopeValue): GroupScope | null {
  if (v.kind === "all") return { kind: "all" };
  if (v.kind === "company") {
    return v.company === null ? null : { kind: "company", company_id: v.company };
  }
  return v.site === null ? null : { kind: "site", site_id: v.site };
}

/** Every site the user can access, named with its company. */
export function useSiteOptions(enabled = true) {
  const sites = useQuery({ ...sitePackagesQueryOptions(), enabled });
  return (sites.data ?? []).map((s) => ({
    value: s.site_id,
    label: `${s.site_name} (${s.company_name})`,
  }));
}

/** Which devices a group can hold. */
export function ScopeFields({
  value,
  onChange,
}: {
  value: ScopeValue;
  onChange: (value: ScopeValue) => void;
}) {
  const everywhere = useAllCompanies();
  const companies = useQuery({ ...companiesQueryOptions, enabled: value.kind === "company" });
  const sites = useSiteOptions(value.kind === "site");
  const kinds = (["all", "company", "site"] as const).filter((k) => k !== "all" || everywhere);
  return (
    <Stack gap="sm">
      <Select
        label="Scope"
        description="Only devices in the scope can be in the group."
        allowDeselect={false}
        data={kinds.map((k) => ({ value: k, label: GROUP_SCOPE[k] }))}
        value={value.kind}
        onChange={(kind) => {
          if (kind !== null) onChange({ ...value, kind });
        }}
      />
      {value.kind === "company" && (
        <Select
          label="Company"
          placeholder="Choose a company"
          searchable
          allowDeselect={false}
          data={(companies.data ?? [])
            .filter((c) => c.archived_at === null || c.id === value.company)
            .map((c) => ({ value: c.id, label: c.name }))}
          value={value.company}
          onChange={(company) => {
            onChange({ ...value, company });
          }}
        />
      )}
      {value.kind === "site" && (
        <Select
          label="Site"
          placeholder="Choose a site"
          searchable
          allowDeselect={false}
          data={sites}
          value={value.site}
          onChange={(site) => {
            onChange({ ...value, site });
          }}
        />
      )}
    </Stack>
  );
}
