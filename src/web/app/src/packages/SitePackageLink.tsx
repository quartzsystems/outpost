// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQuery } from "@tanstack/react-query";
import { PackageLink } from "./PackagePicker";
import { sitePackagesQueryOptions } from "./queries";

/** The package of one of a company's sites, leading to it. */
export function SitePackageLink({ company, site }: { company: string; site: string }) {
  const { data } = useQuery(sitePackagesQueryOptions(company));
  const found = data?.find((s) => s.site_id === site);
  if (found === undefined) return "—";
  return (
    <>
      <PackageLink of={found.package} />
      {found.is_default && " (the default)"}
    </>
  );
}
