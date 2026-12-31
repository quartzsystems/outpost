// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Stack, Text, Title } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { DataTable, type Column } from "../components/DataTable";
import { Pending } from "../components/States";
import { useNow } from "../components/useNow";
import { usePageTitle } from "../components/usePageTitle";
import { Facts, type FactRow } from "../devices/Facts";
import { bytes } from "../devices/units";
import { dateTime } from "../devices/words";
import { tookText } from "../jobs/words";
import {
  remoteSessionQueryOptions,
  type RemoteSessionDetail,
  type RemoteSessionEvent,
} from "./queries";
import { RemoteTransfers } from "./RemoteTransfers";
import { answerText, codecText, detailText, stateText, whatText } from "./words";

/** One remote desktop session: how it went, and what was used in it. */
export function RemoteSessionPage() {
  usePageTitle("Remote Session");
  const { sessionId } = useParams({ strict: false });
  const { data, error } = useQuery({
    ...remoteSessionQueryOptions(sessionId ?? ""),
    // There is no event for what happens in it.
    refetchInterval: ({ state }) => (state.data?.ended_at === null ? 10_000 : false),
  });
  if (data === undefined) return <Pending what="This session" error={error} />;
  return <Session session={data} />;
}

const COLUMNS: Column<RemoteSessionEvent>[] = [
  { key: "at", header: "Time", width: "14rem", render: (e) => dateTime(e.at) },
  { key: "what", header: "Used", render: (e) => whatText(e.what) },
  {
    key: "on",
    header: "",
    width: "8rem",
    render: detailText,
  },
];

/** Whether somebody at the device was asked, and what became of it. */
function askedRows(session: RemoteSessionDetail): FactRow[] {
  const rows: FactRow[] =
    session.asked_at === null
      ? [["Permission", "Not asked for"]]
      : [
          ["Permission asked", dateTime(session.asked_at)],
          ["Signed in then", session.asked_person === "" ? "Nobody" : session.asked_person],
          ["Answer", answerText(session)],
          ["Answered", session.answered_at === null ? null : dateTime(session.answered_at)],
        ];
  if (session.ended_by_person) rows.push(["Ended by", "The person at the device"]);
  return rows;
}

function Session({ session }: { session: RemoteSessionDetail }) {
  const now = useNow(session.ended_at === null);
  const rows = session.events.filter((event) => event.transfer === null);
  const known = (s: string) => (s === "" ? null : s);
  return (
    <Stack gap="lg">
      <Title order={1}>Remote Session</Title>
      <Facts
        title="About"
        rows={[
          ["User", session.user.name],
          ["From", session.ip],
          ["Started", dateTime(session.started_at ?? session.created_at)],
          ["Duration", tookText(session.started_at, session.ended_at, now)],
          ["State", stateText(session)],
          ...askedRows(session),
          ["Path", session.path === "relay" ? "Through the server" : session.path],
          ["Codec", codecText(session.codec)],
          ["Encoder", known(session.encoder)],
          ["Capture", known(session.capture)],
          ["To the viewer", session.ended_at === null ? null : bytes(session.bytes_to_viewer)],
          ["To the device", session.ended_at === null ? null : bytes(session.bytes_to_device)],
        ]}
      />
      <RemoteTransfers session={session.id} events={session.events} />
      <Stack gap="xs" component="section" aria-label="What was used">
        <Title order={2} size="h4">
          What was used
        </Title>
        {rows.length === 0 ? (
          <Text size="sm" c="dimmed">
            None of the tools in the viewer were used.
          </Text>
        ) : (
          <DataTable
            id="remote-session-events"
            label="What was used"
            columns={COLUMNS}
            rows={rows}
            rowKey={(e) => String(e.id)}
            minWidth="30rem"
          />
        )}
      </Stack>
    </Stack>
  );
}
