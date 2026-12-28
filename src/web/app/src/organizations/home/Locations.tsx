// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Group, Stack, Text, Title } from "@mantine/core";
import { IconMapPin } from "@tabler/icons-react";
import type { OrganizationHome } from "./queries";
import classes from "./Home.module.css";

/** The organization's locations, by name. */
export function Locations({ locations }: { locations: OrganizationHome["locations"] }) {
  return (
    <section aria-label="Locations">
      <Stack gap="xs">
        <Group gap="xs" wrap="nowrap">
          <IconMapPin aria-hidden size="1.25rem" stroke={1.5} />
          <Title order={3} size="h4" fw={400}>
            Locations
          </Title>
        </Group>
        {locations.length === 0 ? (
          <Text size="sm" c="dimmed">
            Nothing to show.
          </Text>
        ) : (
          <ul className={classes.list}>
            {locations.map((l) => (
              <li key={l.id} className={classes.row}>
                <IconMapPin aria-hidden size="1rem" stroke={1.5} className={classes.rowIcon} />
                <Text size="sm" truncate>
                  {l.name}
                </Text>
              </li>
            ))}
          </ul>
        )}
      </Stack>
    </section>
  );
}
