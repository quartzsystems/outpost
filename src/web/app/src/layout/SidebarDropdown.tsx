// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Collapse, UnstyledButton } from "@mantine/core";
import { useLocalStorage } from "@mantine/hooks";
import { IconChevronDown, type IconHome } from "@tabler/icons-react";
import { useId, type ReactNode } from "react";
import classes from "./Sidebar.module.css";
import { useSidebarCollapsed } from "./sidebarState";

/**
 * A main sidebar item that holds pages: an entry with an icon, whose arrow on
 * the right hides and shows them. Which are hidden is remembered in this
 * browser, by `id`. With the sidebar collapsed to icons, the pages show alone.
 */
export function SidebarDropdown({
  id,
  label,
  icon: IconComponent,
  children,
}: {
  id: string;
  label: string;
  icon: typeof IconHome;
  children: ReactNode;
}) {
  const [closed, setClosed] = useLocalStorage({
    key: `outpost.sidebar.${id}.collapsed`,
    defaultValue: false,
    getInitialValueInEffect: false,
  });
  const contentId = useId();
  if (useSidebarCollapsed()) return children;
  return (
    <>
      <UnstyledButton
        className={classes.dropdown}
        aria-expanded={!closed}
        aria-controls={contentId}
        onClick={() => {
          setClosed((c) => !c);
        }}
      >
        <IconComponent aria-hidden size="1rem" stroke={1.75} className={classes.dropdownIcon} />
        <span className={classes.dropdownLabel}>{label}</span>
        <IconChevronDown
          aria-hidden
          size="0.875rem"
          stroke={2}
          className={classes.chevron}
          data-collapsed={closed || undefined}
        />
      </UnstyledButton>
      <Collapse expanded={!closed} id={contentId} className={classes.dropdownPages}>
        {children}
      </Collapse>
    </>
  );
}
