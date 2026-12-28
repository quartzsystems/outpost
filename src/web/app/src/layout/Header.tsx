// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Burger } from "@mantine/core";
import { Brand } from "./Brand";
import classes from "./Header.module.css";
import { UserMenu } from "./UserMenu";

/** Height of the header bar, in pixels (Mantine converts it to rem). */
export const HEADER_HEIGHT = 48;

/**
 * Brand, spacer, user: one line, never wrapping. Navigation is in the sidebar;
 * on narrow screens, where that is hidden, a menu button opens it.
 */
export function Header({ menuOpen, onMenuToggle }: { menuOpen: boolean; onMenuToggle: () => void }) {
  return (
    <div className={classes.bar}>
      <Burger
        opened={menuOpen}
        onClick={onMenuToggle}
        hiddenFrom="sm"
        size="sm"
        className={classes.menuButton}
        aria-label={menuOpen ? "Close menu" : "Open menu"}
        aria-expanded={menuOpen}
      />
      <Brand />
      <div className={classes.spacer} />
      <UserMenu />
    </div>
  );
}
