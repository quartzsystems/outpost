// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { RemoteSessionView } from "./queries";

/** "The viewer was closed", from the server's own words for it. */
const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** How a session stands, or how it ended. */
export function stateText(s: RemoteSessionView): string {
  if (s.ended_at !== null) return sentence(s.end_reason ?? "it ended");
  if (s.waiting_since !== null) return "Waiting for the device";
  return s.started_at === null ? "Waiting for the viewer" : "Running";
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
  type_clipboard: "Send Clipboard Keystrokes",
  restart: "Reboot to Normal Mode",
  restart_safe_mode: "Reboot to Safe Mode",
  returned: "The device came back",
};

/** What was used in a session, as the viewer names it. */
export const whatText = (what: string) => WHAT[what] ?? what;
