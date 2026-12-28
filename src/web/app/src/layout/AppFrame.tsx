// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, AppShell, Box, Container, Tooltip } from "@mantine/core";
import { useMediaQuery } from "@mantine/hooks";
import { IconChevronLeft, IconChevronRight } from "@tabler/icons-react";
import { useLocation, useMatches } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import classes from "./AppFrame.module.css";
import { Breadcrumbs } from "./Breadcrumbs";
import { Header, HEADER_HEIGHT } from "./Header";
import { SIDEBARS } from "./sidebars";
import { SidebarCollapsedContext } from "./sidebarState";
import { useResizableSidebar } from "./useResizableSidebar";

/**
 * The signed-in layout: the header bar across the top; the sidebar on the left,
 * which holds all navigation (`staticData.sidebar` picks another than the main
 * one); then the breadcrumb bar and the page, left-aligned under it. The
 * sidebar's edge drags to resize it (double-click for the default width); its
 * button, or dragging it narrow, collapses it to icons. Both are remembered in
 * this browser. On narrow screens it is hidden, and the header's menu button
 * opens it over the page.
 */
export function AppFrame({ children }: { children: ReactNode }) {
  const name = useMatches({
    select: (matches) => matches.find((m) => m.staticData.sidebar)?.staticData.sidebar ?? "main",
  });
  const Sidebar = SIDEBARS[name];
  const side = useResizableSidebar();
  const pathname = useLocation({ select: (location) => location.pathname });
  // The page the menu was opened on: following a link closes it.
  const [openedOn, setOpenedOn] = useState<string | null>(null);
  const menuOpen = openedOn === pathname;
  // Over the page there is room for names, whatever the wide layout shows.
  const narrow = useMediaQuery("(max-width: 47.99em)", false);
  const iconsOnly = side.collapsed && !narrow;

  return (
    <AppShell
      header={{ height: HEADER_HEIGHT }}
      navbar={{ width: side.shown, breakpoint: "sm", collapsed: { mobile: !menuOpen } }}
      transitionDuration={side.resizing ? 0 : 150}
      className={classes.app}
      data-resizing={side.resizing || undefined}
    >
      <AppShell.Header withBorder={false} className={classes.header}>
        <Header
          menuOpen={menuOpen}
          onMenuToggle={() => {
            setOpenedOn(menuOpen ? null : pathname);
          }}
        />
      </AppShell.Header>
      <AppShell.Navbar
        withBorder={false}
        className={classes.sidebar}
        aria-label="Sidebar"
        // Off screen while closed: nothing in it takes the focus.
        inert={narrow && !menuOpen}
      >
        <SidebarCollapsedContext.Provider value={iconsOnly}>
          <div className={classes.sidebarScroll} data-collapsed={iconsOnly || undefined}>
            <Sidebar />
          </div>
        </SidebarCollapsedContext.Provider>
        <Box
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize sidebar"
          tabIndex={0}
          visibleFrom="sm"
          className={classes.sidebarHandle}
          data-active={side.resizing || undefined}
          {...side.handle}
        />
        <SidebarToggle
          collapsed={side.collapsed}
          onToggle={() => {
            side.setCollapsed((c) => !c);
          }}
        />
      </AppShell.Navbar>
      <AppShell.Main>
        <Breadcrumbs />
        <Container fluid px="md" py="md">
          {children}
        </Container>
      </AppShell.Main>
    </AppShell>
  );
}

/** The round button half over the sidebar's edge that collapses and expands it. */
function SidebarToggle({ collapsed, onToggle }: { collapsed: boolean; onToggle: () => void }) {
  const label = collapsed ? "Expand sidebar" : "Collapse sidebar";
  return (
    <Tooltip label={label} position="right" openDelay={300}>
      <ActionIcon
        variant="default"
        radius="xl"
        size="sm"
        visibleFrom="sm"
        className={classes.sidebarToggle}
        aria-label={label}
        aria-expanded={!collapsed}
        onClick={onToggle}
      >
        {/* The chevron points the way the sidebar will move. */}
        {collapsed ? (
          <IconChevronRight aria-hidden size="0.875rem" />
        ) : (
          <IconChevronLeft aria-hidden size="0.875rem" />
        )}
      </ActionIcon>
    </Tooltip>
  );
}
