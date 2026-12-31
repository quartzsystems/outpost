// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// Communicator policies in words, and what a new one says.

import type { CommunicatorPolicy } from "./queries";

export type TraySettings = CommunicatorPolicy["tray"];
export type SessionSettings = CommunicatorPolicy["sessions"];

export const MAX_LINKS = 5;

export const ASK: readonly { value: SessionSettings["ask"]; label: string; about: string }[] = [
  { value: "never", label: "Never", about: "A session starts at once." },
  {
    value: "signed_in",
    label: "When someone is signed in",
    about: "At the sign-in screen and on a locked screen a session starts without a question.",
  },
  {
    value: "always",
    label: "Always",
    about: "Also where nobody may be there to answer. Without an answer, the choice below applies.",
  },
];

export const UNANSWERED: readonly { value: SessionSettings["unanswered"]; label: string }[] = [
  { value: "deny", label: "Deny" },
  { value: "allow", label: "Allow" },
];

/** What a new policy says. */
export const newCommunicator = (): { tray: TraySettings; sessions: SessionSettings } => ({
  tray: {
    show: false,
    name: "Outpost",
    about: true,
    contact: false,
    contact_text: "",
    links: [],
    session_status: true,
  },
  sessions: {
    ask: "never",
    wait_seconds: 30,
    unanswered: "deny",
    message: "",
    notify_start: true,
    show_who: true,
    banner: true,
    may_end: false,
    notify_end: false,
  },
});

/** The name as a device shows it. */
export const nameFor = (name: string, company: string, device: string) =>
  name
    .split("{company}")
    .map((part) => part.replaceAll("{device}", device))
    .join(company);

/** What is wrong with a link's address, if anything. The server checks it too. */
export function addressError(url: string): string | null {
  const parsed = /^https:\/\/[^\s/?#@]+([/?#]\S*)?$/i.test(url.trim());
  return parsed ? null : "Enter an https:// address.";
}
