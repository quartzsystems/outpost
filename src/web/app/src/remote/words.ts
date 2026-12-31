// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { RemoteSessionEvent, RemoteSessionView } from "./queries";

/** "The viewer was closed", from the server's own words for it. */
const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** How a session stands, or how it ended. */
export function stateText(s: RemoteSessionView): string {
  if (s.ended_at !== null) return sentence(s.end_reason ?? "it ended");
  if (s.waiting_since !== null) return "Waiting for the device";
  if (s.asked_at !== null && s.answer === null) return "Waiting for the person at the device";
  return s.started_at === null ? "Waiting for the viewer" : "Running";
}

const ANSWER: Record<string, string> = {
  allowed: "Allowed",
  denied: "Denied",
  unanswered: "No answer",
};

/** What whoever was at the device said to it; null if nobody was asked. */
export function answerText(s: RemoteSessionView): string | null {
  if (s.asked_at === null) return null;
  if (s.answer === null) return s.ended_at === null ? "Not yet" : "Ended before there was one";
  return ANSWER[s.answer] ?? s.answer;
}

const CODEC: Record<string, string> = {
  h264: "H.264",
  tiles: "Outpost Tiles",
  plain: "Uncompressed",
};

/** What the pictures were sent as; null until the device has said. */
export const codecText = (codec: string) => (codec === "" ? null : (CODEC[codec] ?? codec));

const WHAT: Record<string, string> = {
  suspend_input: "Suspend My Input",
  block_input: "Block Guest Input",
  blank_screens: "Blank Guest Monitor",
  stay_awake: "Acquire Wake Lock",
  share_clipboard: "Share Clipboard",
  secure_attention: "Send Ctrl+Alt+Del",
  lock_screen: "Lock Screen",
  type_clipboard: "Send Clipboard Keystrokes",
  restart: "Reboot to Normal Mode",
  restart_safe_mode: "Reboot to Safe Mode",
  returned: "The device came back",
  printing: "Activate Remote Printing",
  printed: "Printed",
  sound: "Device Sound",
  share_screen: "Share My Desktop",
  screenshot: "Screenshot",
  credentials_stored: "Credentials stored",
  credentials_sent: "Credentials sent to the screen",
  credentials_forgotten: "Credentials forgotten",
  permission: "Permission for another logon session",
};

const ABILITY: Record<string, string> = {
  control: "Mouse and keyboard",
  restart: "Reboot and Reconnect",
  safe_mode: "Reboot to Safe Mode",
  store_credentials: "Prompt For Storage",
  send_credentials: "Send To Screen",
  clipboard_pictures: "Pictures on the clipboard",
  print: "Activate Remote Printing",
  logon_sessions: "Other logon sessions",
  files: "File Transfer",
  drop_targets: "Dropping files where they belong",
  show_screen: "Share My Desktop",
  screenshots: "Screenshots",
  h264: "H.264",
  ask_permission: "Ask For Permission",
};

/** What a device can do or not, as the viewer names it. */
export const abilityName = (can: string) => ABILITY[can] ?? WHAT[can] ?? can;

/** What was used in a session, as the viewer names it. */
export const whatText = (what: string) => WHAT[what] ?? what;

/** What there is to say of it beyond that: on, off, or how much. */
export function detailText({ what, on, pages }: RemoteSessionEvent): string {
  if (pages !== null && pages > 0) return pages === 1 ? "1 page" : `${String(pages)} pages`;
  if (on === null) return "";
  if (what === "permission") return on ? "Allowed" : "Not allowed";
  return on ? "On" : "Off";
}

/** How a transfer ended: "Done", or the server's words for why not. */
export const endedText = sentence;
