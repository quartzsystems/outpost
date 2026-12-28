// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { IconBuilding } from "@tabler/icons-react";
import { useLocation } from "@tanstack/react-router";
import { ADMIN_SECTIONS, adminPagesFor } from "../admin/pages";
import { usePermissions } from "../auth/guards";
import classes from "./Sidebar.module.css";
import { SidebarLink } from "./SidebarLink";
import { SidebarSection } from "./SidebarSection";

/**
 * The navigation outside an organization: Organizations, then the headers of
 * Admin with the pages the user may open under each.
 */
export function MainSidebar() {
  const pathname = useLocation({ select: (location) => location.pathname });
  const pages = adminPagesFor(usePermissions());
  const isOpen = (to: string) => pathname === to || pathname.startsWith(`${to}/`);
  return (
    <div className={classes.top}>
      <SidebarLink
        label="Organizations"
        icon={IconBuilding}
        active={isOpen("/organizations")}
        link={{ to: "/organizations" }}
      />
      {ADMIN_SECTIONS.map((section) => {
        const under = pages.filter((p) => p.section === section);
        // A header with nothing under it is left out.
        if (under.length === 0) return null;
        return (
          <SidebarSection key={section} id={`main.${section.toLowerCase()}`} title={section}>
            {under.map(({ label, to, icon }) => (
              <SidebarLink key={to} label={label} icon={icon} active={isOpen(to)} link={{ to }} />
            ))}
          </SidebarSection>
        );
      })}
    </div>
  );
}
