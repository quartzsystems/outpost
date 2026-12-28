// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor } from "@mantine/core";
import { Link } from "@tanstack/react-router";
import type { DeviceGroup } from "./queries";

/** A group's name, leading to its page. */
export function GroupLink({ of }: { of: Pick<DeviceGroup, "short_id" | "name"> }) {
  return (
    <Anchor
      size="sm"
      renderRoot={(props) => (
        <Link to="/groups/$shortId" params={{ shortId: String(of.short_id) }} {...props} />
      )}
    >
      {of.name}
    </Anchor>
  );
}
