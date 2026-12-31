// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { Schemas } from "../api/client";

/** The hypervisor that a device is a virtual machine on. */
export function HypervisorLink({ of }: { of: Schemas["HypervisorView"] }) {
  return (
    <Anchor
      size="sm"
      truncate
      display="block"
      renderRoot={(props) => (
        <Link to="/devices/$shortId" params={{ shortId: String(of.short_id) }} {...props} />
      )}
    >
      {of.name}
    </Anchor>
  );
}
