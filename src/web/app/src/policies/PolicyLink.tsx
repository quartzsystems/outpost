// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { Schemas } from "../api/client";

/** A policy's name, leading to its page. */
export function PolicyLink({ policy }: { policy: Pick<Schemas["NamedView"], "short_id" | "name"> }) {
  return (
    <Anchor
      size="sm"
      renderRoot={(props) => (
        <Link to="/policies/$shortId" params={{ shortId: String(policy.short_id) }} {...props} />
      )}
    >
      {policy.name}
    </Anchor>
  );
}
