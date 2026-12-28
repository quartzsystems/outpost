// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the page itself, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { packageQueryOptions } from "./queries";

/** The package of the page being shown, from the address. */
export function useCurrentPackage() {
  const { shortId } = useParams({ strict: false });
  return useQuery(packageQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a package: its name. */
export function PackageCrumb(): string {
  return useCurrentPackage().data?.name ?? "Package";
}
