// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Stack, Tabs, Title } from "@mantine/core";
import { useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { usePageTitle } from "../components/usePageTitle";

const TABS = [
  { value: "policies", label: "Policies", to: "/policies" },
  { value: "packages", label: "Packages", to: "/policies/packages" },
  { value: "assignments", label: "Assignments", to: "/policies/assignments" },
] as const;

/** One tab of Policies & Packages; each has an address of its own. */
export function PoliciesTabs({
  tab,
  children,
}: {
  tab: (typeof TABS)[number]["value"];
  children: ReactNode;
}) {
  usePageTitle("Policies & Packages");
  const navigate = useNavigate();
  return (
    <Stack gap="md">
      <Title order={1}>Policies &amp; Packages</Title>
      <Tabs
        value={tab}
        onChange={(value) => {
          const to = TABS.find((t) => t.value === value)?.to;
          if (to !== undefined) void navigate({ to });
        }}
      >
        <Tabs.List>
          {TABS.map((t) => (
            <Tabs.Tab key={t.value} value={t.value}>
              {t.label}
            </Tabs.Tab>
          ))}
        </Tabs.List>
        <Tabs.Panel value={tab} pt="md">
          <Stack gap="md">{children}</Stack>
        </Tabs.Panel>
      </Tabs>
    </Stack>
  );
}
