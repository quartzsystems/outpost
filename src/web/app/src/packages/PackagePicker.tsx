// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Select } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { Schemas } from "../api/client";
import { useCan } from "../auth/guards";
import { packagesQueryOptions, useAssignPackage, type SitePackage } from "./queries";

/** What stands for no package of its own. */
const DEFAULT = "default";

/** A package's name, leading to its page. */
export function PackageLink({ of }: { of: Pick<Schemas["NamedView"], "short_id" | "name"> }) {
  return (
    <Anchor
      size="sm"
      renderRoot={(props) => (
        <Link to="/packages/$shortId" params={{ shortId: String(of.short_id) }} {...props} />
      )}
    >
      {of.name}
    </Anchor>
  );
}

/**
 * The package a site has, and for who may assign packages a choice of another
 * or the default.
 */
export function PackagePicker({
  site,
  disabled = false,
}: {
  site: Pick<SitePackage, "site_id" | "site_name" | "package" | "is_default">;
  disabled?: boolean;
}) {
  const canAssign = useCan("policies.manage") && !disabled;
  const packages = useQuery({ ...packagesQueryOptions, enabled: canAssign });
  const assign = useAssignPackage();
  if (!canAssign) return <PackageLink of={site.package} />;

  const usual = site.is_default
    ? site.package.name
    : packages.data?.find((p) => p.is_default)?.name;
  // The choice follows a click at once; the server's answer comes after.
  const current = assign.isPending
    ? (assign.variables.package ?? DEFAULT)
    : site.is_default
      ? DEFAULT
      : site.package.id;
  const known = packages.data ?? (site.is_default ? [] : [site.package]);
  return (
    <Select
      size="xs"
      maw="20rem"
      aria-label={`Package of ${site.site_name}`}
      data={[
        { value: DEFAULT, label: usual === undefined ? "The default" : `The default (${usual})` },
        ...known.map((p) => ({ value: p.id, label: p.name })),
      ]}
      value={current}
      allowDeselect={false}
      disabled={assign.isPending}
      error={assign.error?.message}
      onChange={(v) => {
        if (v !== null && v !== current) {
          assign.mutate({ sites: [site.site_id], package: v === DEFAULT ? null : v });
        }
      }}
    />
  );
}
