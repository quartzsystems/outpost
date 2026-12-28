// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useQuery } from "@tanstack/react-query";
import { IconArrowLeft } from "@tabler/icons-react";
import { useLocation, useParams } from "@tanstack/react-router";
import {
  ORGANIZATION_HOME,
  SIDEBAR_PAGES,
  type OrganizationSection,
} from "../organizations/sections";
import { organizationSidebarQueryOptions } from "../organizations/sidebarQueries";
import classes from "./Sidebar.module.css";
import { SidebarLink } from "./SidebarLink";
import { SidebarSection } from "./SidebarSection";

/**
 * The sidebar inside one organization: the way back to all of them, Home, then the headers of its layout
 * (its own, or the default set in Admin) with the pages under each.
 */
export function OrganizationSidebar() {
  const pathname = useLocation({ select: (location) => location.pathname });
  // Not `from` the route: the route names this sidebar, so its types would loop.
  const shortId = useParams({ strict: false }).shortId ?? "";
  const home = `/organizations/${shortId}`;
  const layout = useQuery(organizationSidebarQueryOptions(shortId));
  const link = ({ label, to, icon }: OrganizationSection) => {
    const path = to.replace("$shortId", shortId);
    return (
      <SidebarLink
        key={to}
        label={label}
        icon={icon}
        // Home is marked only on itself, not on the pages below it.
        active={to === ORGANIZATION_HOME.to ? pathname === home : pathname.startsWith(path)}
        link={{ to, params: { shortId }, activeOptions: { exact: to === ORGANIZATION_HOME.to } }}
      />
    );
  };
  return (
    <div className={classes.top}>
      <SidebarLink
        label="All Organizations"
        icon={IconArrowLeft}
        active={false}
        // Not marked as the current page, though its address starts this one's.
        link={{ to: "/organizations", activeOptions: { exact: true } }}
      />
      {link(ORGANIZATION_HOME)}
      {layout.data?.groups
        // A header with nothing under it is left out.
        .filter((g) => g.items.length > 0)
        .map((g) => (
          <SidebarSection
            key={g.title}
            // Whether it is collapsed is remembered by name.
            id={`organization.${g.title.toLowerCase()}`}
            title={g.title}
          >
            {g.items.map((page) => link(SIDEBAR_PAGES[page]))}
          </SidebarSection>
        ))}
    </div>
  );
}
