// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { usePageTitle } from "../components/usePageTitle";
import { useDeviceEvents } from "../devices/useDeviceEvents";
import { AlertList } from "./AlertList";

/** Every alert the user may see. */
export function AlertsPage() {
  usePageTitle("Alerts");
  useDeviceEvents();
  return <AlertList />;
}
