// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Stack, Text, Tooltip, UnstyledButton } from "@mantine/core";
import { IconClock, IconStarFilled } from "@tabler/icons-react";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { CompanyAvatar } from "./CompanyAvatar";
import type { Shortcut } from "./queries";
import classes from "./Shortcuts.module.css";

function Tile({ company }: { company: Shortcut }) {
  return (
    <Tooltip label={company.name} openDelay={400}>
      <li className={classes.tile}>
        <UnstyledButton
          className={classes.link}
          renderRoot={(props) => (
            <Link to="/companies/$shortId" params={{ shortId: String(company.short_id) }} {...props} />
          )}
        >
          <Stack gap={6} align="center">
            <CompanyAvatar name={company.name} logoUrl={company.logo_url} />
            <Text size="xs" ta="center" truncate w="100%">
              {company.name}
            </Text>
          </Stack>
        </UnstyledButton>
      </li>
    </Tooltip>
  );
}

/** A titled row of companies, such as Recents. */
export function ShortcutSection({
  title,
  icon,
  companies,
  empty,
}: {
  title: string;
  icon: ReactNode;
  companies: readonly Shortcut[];
  empty: string;
}) {
  return (
    <Stack component="section" aria-label={title} gap="sm">
      <Group gap="xs">
        {icon}
        <Text component="h2" size="md" fw={600}>
          {title}
        </Text>
      </Group>
      {companies.length === 0 ? (
        <Text size="sm" c="dimmed">
          {empty}
        </Text>
      ) : (
        <Group component="ul" gap="sm" m={0} p={0} style={{ listStyle: "none" }}>
          {companies.map((company) => (
            <Tile key={company.id} company={company} />
          ))}
        </Group>
      )}
    </Stack>
  );
}

export function RecentsIcon() {
  return <IconClock aria-hidden size="1.125rem" stroke={1.75} />;
}

export function FavoritesIcon() {
  return <IconStarFilled aria-hidden size="1.125rem" color="var(--mantine-primary-color-filled)" />;
}
