// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Button, Group, Stack, Text } from "@mantine/core";
import { IconDownload } from "@tabler/icons-react";
import type { components } from "../api/schema";

type Viewer = components["schemas"]["ViewerDownload"];

const SYSTEMS: Record<string, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };

/** The system of whoever looks at this page; undefined on a phone or a tablet. */
export function ownSystem(agent: string): string | undefined {
  if (/android|iphone|ipad/i.test(agent)) return undefined;
  if (/windows/i.test(agent)) return "windows";
  if (/macintosh|mac os/i.test(agent)) return "macos";
  return /linux|x11/i.test(agent) ? "linux" : undefined;
}

function label({ system, format }: Viewer): string {
  if (format === "deb") return "Debian, Ubuntu (.deb)";
  if (format === "rpm") return "Fedora, Red Hat (.rpm)";
  return system === "linux" ? "Any Linux (one file)" : (SYSTEMS[system] ?? system);
}

/** The viewers this server has: the visitor's own system first. */
export function ViewerDownloads({ viewers }: { viewers: Viewer[] }) {
  const own = ownSystem(window.navigator.userAgent);
  const mine = viewers.filter((viewer) => viewer.system === own);
  const others = viewers.filter((viewer) => viewer.system !== own);
  if (viewers.length === 0) {
    return <Text size="sm">This server has no viewer to download.</Text>;
  }
  return (
    <Stack gap="xs">
      {own !== undefined && mine.length === 0 && (
        <Text size="sm">There is no viewer for {SYSTEMS[own]} yet.</Text>
      )}
      <Group gap="sm">
        {mine.map((viewer) => (
          <Button
            key={viewer.path}
            component="a"
            variant="default"
            href={viewer.path}
            download
            leftSection={<IconDownload aria-hidden size="1rem" />}
          >
            {label(viewer)}
          </Button>
        ))}
      </Group>
      {others.length > 0 && (
        <Group gap="md">
          <Text size="sm" c="dimmed">
            {mine.length > 0 ? "For another computer:" : "Download for:"}
          </Text>
          {others.map((viewer) => (
            <Anchor key={viewer.path} size="sm" href={viewer.path} download>
              {label(viewer)}
            </Anchor>
          ))}
        </Group>
      )}
    </Stack>
  );
}
