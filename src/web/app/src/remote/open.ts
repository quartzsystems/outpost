// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/** Has Windows open the viewer with this link. The page stays where it is. */
export function openViewer(link: string): void {
  window.location.assign(link);
}
