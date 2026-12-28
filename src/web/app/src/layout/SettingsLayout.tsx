// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { NavLink } from "@mantine/core";
import { Link, useLocation } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { ADMIN_SECTIONS, adminPagesFor } from "../admin/pages";
import { usePermissions } from "../auth/guards";
import classes from "./SettingsLayout.module.css";

/** A settings page, beside the list of those the user may open. */
export function SettingsLayout({ children }: { children: ReactNode }) {
  const pathname = useLocation({ select: (location) => location.pathname });
  const pages = adminPagesFor(usePermissions());
  return (
    <div className={classes.layout}>
      <nav aria-label="Settings" className={classes.nav}>
        {ADMIN_SECTIONS.map((section) => {
          const under = pages.filter((p) => p.section === section);
          // A header with nothing under it is left out.
          if (under.length === 0) return null;
          return (
            <section key={section} aria-label={section}>
              <h2 className={classes.heading}>{section}</h2>
              <div className={classes.links}>
                {under.map(({ label, to, icon: PageIcon }) => {
                  const active = pathname === to || pathname.startsWith(`${to}/`);
                  return (
                    <NavLink
                      key={to}
                      label={label}
                      leftSection={<PageIcon aria-hidden size="1rem" stroke={1.75} />}
                      active={active}
                      aria-current={active ? "page" : undefined}
                      className={classes.link}
                      renderRoot={(props) => <Link to={to} {...props} />}
                    />
                  );
                })}
              </div>
            </section>
          );
        })}
      </nav>
      <div className={classes.page}>{children}</div>
    </div>
  );
}
