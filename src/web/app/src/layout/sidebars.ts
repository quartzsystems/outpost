// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import type { ComponentType } from "react";
import { MainSidebar } from "./MainSidebar";
import { OrganizationSidebar } from "./OrganizationSidebar";

/**
 * The sidebars a page can show. Every page shows `main` unless its route asks
 * for another with `staticData.sidebar`.
 */
const ALL = {
  main: MainSidebar,
  organization: OrganizationSidebar,
} satisfies Record<string, ComponentType>;

export type SidebarName = keyof typeof ALL;

export const SIDEBARS: Readonly<Record<SidebarName, ComponentType>> = ALL;
