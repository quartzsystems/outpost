// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  IconBan,
  IconBell,
  IconBuilding,
  IconBuildingCommunity,
  IconCalendarTime,
  IconDeviceDesktop,
  IconDevices,
  IconDownload,
  IconHistory,
  IconLayoutDashboard,
  IconListCheck,
  IconPackages,
  IconRefresh,
  IconRobot,
  IconSettings,
  IconShieldCheck,
  IconStack2,
  IconTool,
} from "@tabler/icons-react";
import { useLocation, type LinkProps } from "@tanstack/react-router";
import { adminPagesFor } from "../admin/pages";
import { usePermissions } from "../auth/guards";
import classes from "./Sidebar.module.css";
import { SidebarDropdown } from "./SidebarDropdown";
import { SidebarLink } from "./SidebarLink";

/**
 * The navigation outside a company: seven items, of which Clients, Endpoints,
 * Automations, Patching and Settings hold pages. Settings is there for users who may open any of it.
 */
export function MainSidebar() {
  const pathname = useLocation({ select: (location) => location.pathname });
  const hasSettings = adminPagesFor(usePermissions()).length > 0;
  const page = (label: string, to: NonNullable<LinkProps["to"]>, icon: typeof IconBell) => (
    <SidebarLink
      label={label}
      icon={icon}
      active={pathname === to || pathname.startsWith(`${to}/`)}
      link={{ to }}
    />
  );
  return (
    <div className={classes.top}>
      {page("Dashboard", "/dashboard", IconLayoutDashboard)}
      <SidebarDropdown id="main.clients" label="Clients" icon={IconBuildingCommunity}>
        {page("Clients", "/clients", IconBuilding)}
      </SidebarDropdown>
      <SidebarDropdown id="main.endpoints" label="Endpoints" icon={IconDevices}>
        {page("Devices", "/devices", IconDeviceDesktop)}
        {page("Groups", "/groups", IconStack2)}
        {page("Policies", "/policies", IconShieldCheck)}
        {page("Packages", "/packages", IconPackages)}
      </SidebarDropdown>
      {page("Alerts", "/alerts", IconBell)}
      <SidebarDropdown id="main.automations" label="Automations" icon={IconRobot}>
        {page("Tasks", "/tasks", IconListCheck)}
        {page("Scheduled Tasks", "/scheduled-tasks", IconCalendarTime)}
        {page("Task History", "/task-history", IconHistory)}
      </SidebarDropdown>
      <SidebarDropdown id="main.patching" label="Patching" icon={IconRefresh}>
        {page("Updates", "/updates", IconDownload)}
        {page("Update History", "/update-history", IconHistory)}
        {page("Exclusions", "/exclusions", IconBan)}
      </SidebarDropdown>
      {hasSettings && (
        <SidebarDropdown id="main.settings" label="Settings" icon={IconSettings}>
          {page("Settings", "/settings", IconTool)}
        </SidebarDropdown>
      )}
    </div>
  );
}
