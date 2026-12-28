// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Title } from "@mantine/core";
import { usePageTitle } from "./usePageTitle";

/** A page with nothing on it yet but its title. */
export function BlankPage({ title }: { title: string }) {
  usePageTitle(title);
  return <Title order={1}>{title}</Title>;
}
