// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  IconBell,
  IconCode,
  IconDevices,
  IconHome,
  IconMapPin,
  IconRefresh,
  IconShieldCheck,
} from "@tabler/icons-react";
import type { Schemas } from "../api/client";

/** A page the sidebar can list, as the server names it. */
export type SidebarPage = Schemas["SidebarPage"];

/** A page of one organization, below /organizations/$shortId. */
export interface OrganizationSection {
  label: string;
  to:
    | "/organizations/$shortId"
    | "/organizations/$shortId/devices"
    | "/organizations/$shortId/locations"
    | "/organizations/$shortId/alerts"
    | "/organizations/$shortId/scripts"
    | "/organizations/$shortId/patching"
    | "/organizations/$shortId/policies";
  icon: typeof IconHome;
}

export const ORGANIZATION_HOME: OrganizationSection = {
  label: "Home",
  to: "/organizations/$shortId",
  icon: IconHome,
};

/** The pages the sidebar can list, by the server's name for each. */
export const SIDEBAR_PAGES: Readonly<Record<SidebarPage, OrganizationSection>> = {
  devices: { label: "Devices", to: "/organizations/$shortId/devices", icon: IconDevices },
  locations: { label: "Locations", to: "/organizations/$shortId/locations", icon: IconMapPin },
  alerts: { label: "Alerts", to: "/organizations/$shortId/alerts", icon: IconBell },
  scripts: { label: "Scripts", to: "/organizations/$shortId/scripts", icon: IconCode },
  patching: { label: "Patching", to: "/organizations/$shortId/patching", icon: IconRefresh },
  policies: { label: "Policies", to: "/organizations/$shortId/policies", icon: IconShieldCheck },
};

/** Every page, in the built-in order. */
export const SIDEBAR_PAGE_ORDER: readonly SidebarPage[] = [
  "devices",
  "locations",
  "alerts",
  "scripts",
  "patching",
  "policies",
];
