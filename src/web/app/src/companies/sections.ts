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

/** A page of one company, below /companies/$shortId. */
export interface CompanySection {
  label: string;
  to:
    | "/companies/$shortId"
    | "/companies/$shortId/devices"
    | "/companies/$shortId/sites"
    | "/companies/$shortId/alerts"
    | "/companies/$shortId/scripts"
    | "/companies/$shortId/patching"
    | "/companies/$shortId/policies";
  icon: typeof IconHome;
}

export const COMPANY_HOME: CompanySection = {
  label: "Home",
  to: "/companies/$shortId",
  icon: IconHome,
};

/** The pages the sidebar can list, by the server's name for each. */
export const SIDEBAR_PAGES: Readonly<Record<SidebarPage, CompanySection>> = {
  devices: { label: "Devices", to: "/companies/$shortId/devices", icon: IconDevices },
  sites: { label: "Sites", to: "/companies/$shortId/sites", icon: IconMapPin },
  alerts: { label: "Alerts", to: "/companies/$shortId/alerts", icon: IconBell },
  scripts: { label: "Scripts", to: "/companies/$shortId/scripts", icon: IconCode },
  patching: { label: "Patching", to: "/companies/$shortId/patching", icon: IconRefresh },
  policies: { label: "Policies", to: "/companies/$shortId/policies", icon: IconShieldCheck },
};

/** Every page, in the built-in order. */
export const SIDEBAR_PAGE_ORDER: readonly SidebarPage[] = [
  "devices",
  "sites",
  "alerts",
  "scripts",
  "patching",
  "policies",
];
