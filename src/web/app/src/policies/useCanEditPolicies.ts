// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useAllCompanies, useCan } from "../auth/guards";

/** A policy may apply anywhere, so changing one also needs every company. */
export function useCanEditPolicies(): boolean {
  const canManage = useCan("policies.manage");
  return useAllCompanies() && canManage;
}
