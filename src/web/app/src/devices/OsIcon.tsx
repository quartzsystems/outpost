// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { IconBrandApple, IconBrandLinux, IconBrandWindows } from "@tabler/icons-react";
import type { DeviceView } from "./queries";

const ICONS = { windows: IconBrandWindows, macos: IconBrandApple, linux: IconBrandLinux };

/** The mark of an operating system family. */
export function OsIcon({ family }: { family: DeviceView["os_family"] }) {
  const Icon = ICONS[family];
  return <Icon aria-hidden size="1rem" stroke={1.75} style={{ flex: "none" }} />;
}
