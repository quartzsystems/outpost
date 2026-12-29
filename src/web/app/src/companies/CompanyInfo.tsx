// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Paper, Stack, Text, Title } from "@mantine/core";
import { IconPencil } from "@tabler/icons-react";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { useCan } from "../auth/guards";
import { useCompanyPageTitle, useCurrentCompany } from "./CompanyPage";
import type { Site } from "./queries";

const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

function addressLines(s: Site): string[] {
  const region = [s.region, s.postal_code].filter(Boolean).join(" ");
  const place = [s.city, region].filter(Boolean).join(", ");
  return [s.address_1, s.address_2, place, s.country].filter(
    (line): line is string => Boolean(line),
  );
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Stack component="div" gap={2}>
      <Text component="dt" size="xs" c="dimmed">
        {label}
      </Text>
      <Text component="dd" size="sm" m={0} style={{ overflowWrap: "anywhere", whiteSpace: "pre-line" }}>
        {children}
      </Text>
    </Stack>
  );
}

/** A company's first tab: what is known of the company itself. */
export function CompanyInfo() {
  useCompanyPageTitle();
  const mayEdit = useCan("companies.edit");
  const company = useCurrentCompany().data;
  if (company === undefined) return null;
  const site = company.primary_site;
  return (
    <Paper withBorder p="md" maw="40rem">
      <Group justify="space-between" mb="sm">
        <Title order={2} size="h4">
          Information
        </Title>
        {mayEdit && company.archived_at === null && (
          <Button
            variant="default"
            size="xs"
            leftSection={<IconPencil aria-hidden size="1rem" stroke={1.75} />}
            renderRoot={(props) => (
              <Link
                to="/companies/$shortId/edit"
                params={{ shortId: String(company.short_id) }}
                {...props}
              />
            )}
          >
            Edit
          </Button>
        )}
      </Group>
      <Stack component="dl" gap="sm" m={0}>
        <Fact label="Name">{company.name}</Fact>
        <Fact label="Description">{company.description === "" ? "—" : company.description}</Fact>
        <Fact label="Primary Site">
          {site === null ? "—" : [site.name, ...addressLines(site)].join("\n")}
        </Fact>
        <Fact label="Sites">{company.site_count}</Fact>
        <Fact label="Agents">{company.device_count}</Fact>
        <Fact label="Date Created">{DATE.format(new Date(company.created_at))}</Fact>
      </Stack>
    </Paper>
  );
}
