// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Anchor, Box, Button, Divider, Group, Image, Paper, Stack, Text } from "@mantine/core";
import type { ReactNode } from "react";
import markUrl from "../assets/outpost-mark-color.svg";
import { nameFor, type SessionSettings, type TraySettings } from "./communicatorWords";

const COMPANY = "Example Company";
const DEVICE = "Front Desk";
const TECHNICIAN = "Alex Example";

/** What the person at a device sees, as the settings make it. Nothing in it can be used. */
export function CommunicatorPreview({
  tray,
  sessions,
  iconUrl,
}: {
  tray: TraySettings;
  sessions: SessionSettings;
  iconUrl: string | null;
}) {
  const icon = <Image src={iconUrl ?? markUrl} alt="" h="1.25rem" w="1.25rem" fit="contain" />;
  const name = nameFor(tray.name.trim(), COMPANY, DEVICE);
  const who = sessions.show_who ? TECHNICIAN : "A technician";
  return (
    <Stack gap="md" component="aside" aria-label="Preview">
      <Part title="Tray Menu">
        {tray.show ? (
          <TrayMenu tray={tray} name={name} icon={icon} mayEnd={sessions.may_end} />
        ) : (
          <None>No icon in the tray.</None>
        )}
      </Part>
      <Part title="Question">
        {sessions.ask === "never" ? (
          <None>Sessions start without a question.</None>
        ) : (
          <Paper withBorder p="sm" bg="dark.6">
            <Stack gap="xs">
              <Group gap="xs" wrap="nowrap">
                {icon}
                <Text size="sm" fw={600} truncate>
                  {name}
                </Text>
              </Group>
              <Text size="sm">{who} would like to see and control this screen.</Text>
              {sessions.message.trim() !== "" && (
                <Text size="sm" style={{ overflowWrap: "anywhere" }}>
                  {sessions.message.trim()}
                </Text>
              )}
              <Group justify="space-between" wrap="nowrap">
                <Text size="xs" c="dimmed">
                  {sessions.unanswered === "deny" ? "Denied" : "Allowed"} in{" "}
                  {String(sessions.wait_seconds)} seconds
                </Text>
                <Group gap="xs" wrap="nowrap">
                  <Shown primary>Allow</Shown>
                  <Shown>Deny</Shown>
                </Group>
              </Group>
            </Stack>
          </Paper>
        )}
      </Part>
      <Part title="Banner">
        {sessions.banner ? (
          <Paper withBorder px="sm" py={6} bg="dark.6">
            <Group gap="xs" wrap="nowrap" justify="space-between">
              <Group gap="xs" wrap="nowrap" miw={0}>
                {icon}
                <Text size="sm" truncate>
                  {who} is connected
                </Text>
              </Group>
              {sessions.may_end && <Shown>End Session</Shown>}
            </Group>
          </Paper>
        ) : (
          <None>No banner during a session.</None>
        )}
      </Part>
    </Stack>
  );
}

function TrayMenu({
  tray,
  name,
  icon,
  mayEnd,
}: {
  tray: TraySettings;
  name: string;
  icon: ReactNode;
  mayEnd: boolean;
}) {
  const contact = tray.contact ? tray.contact_text.trim() : "";
  const links = tray.links.filter((l) => l.label.trim() !== "");
  const parts = [
    tray.about && (
      <Stack gap={0} key="about">
        <Text size="sm" fw={600}>
          About This Device
        </Text>
        {[
          "Device name: PC-0042",
          `Friendly name: ${DEVICE}`,
          `Company: ${COMPANY}`,
          "Site: Main Office",
          "Agent version: 0.1.0",
          "Connected",
        ].map((l) => (
          <Text size="xs" c="dimmed" key={l}>
            {l}
          </Text>
        ))}
      </Stack>
    ),
    contact !== "" && (
      <Stack gap={0} key="contact">
        <Text size="sm" fw={600}>
          Contact
        </Text>
        <Text size="xs" style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>
          {contact}
        </Text>
      </Stack>
    ),
    links.length > 0 && (
      <Stack gap={2} key="links">
        {links.map((l, i) => (
          <Anchor component="span" size="sm" key={i}>
            {l.label}
          </Anchor>
        ))}
      </Stack>
    ),
    tray.session_status && (
      <Stack gap={0} key="status">
        <Text size="sm" fw={600}>
          Remote Session
        </Text>
        <Text size="xs" c="dimmed">
          Nobody is connected
        </Text>
        {mayEnd && (
          <Text size="xs" c="dimmed">
            During a session: End Session
          </Text>
        )}
      </Stack>
    ),
  ].filter((p) => p !== false);
  return (
    <Paper withBorder p="sm" bg="dark.6" maw="18rem">
      <Stack gap="xs">
        <Group gap="xs" wrap="nowrap">
          {icon}
          <Text size="sm" fw={600} truncate>
            {name}
          </Text>
        </Group>
        {parts.map((part, i) => (
          <Box key={i}>
            <Divider mb="xs" />
            {part}
          </Box>
        ))}
      </Stack>
    </Paper>
  );
}

function Part({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Stack gap={4} role="group" aria-label={title}>
      <Text size="xs" c="dimmed" fw={600}>
        {title}
      </Text>
      {children}
    </Stack>
  );
}

const None = ({ children }: { children: ReactNode }) => (
  <Text size="sm" c="dimmed">
    {children}
  </Text>
);

/** A button that is only shown. */
const Shown = ({ primary = false, children }: { primary?: boolean; children: ReactNode }) => (
  <Button component="span" size="compact-xs" variant={primary ? "filled" : "default"} aria-hidden>
    {children}
  </Button>
);
