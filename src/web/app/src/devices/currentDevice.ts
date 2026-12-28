// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Apart from the page itself, which the breadcrumb bar must not load.

import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { deviceQueryOptions } from "./queries";

/** The device of the page being shown, from the address. */
export function useCurrentDevice() {
  const { shortId } = useParams({ strict: false });
  return useQuery(deviceQueryOptions(shortId ?? ""));
}

/** The breadcrumb for a device: its name. */
export function DeviceCrumb(): string {
  return useCurrentDevice().data?.name ?? "Device";
}
