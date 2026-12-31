// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is at a point of the desktop, for somebody who drops files there.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::path::PathBuf;

/// Where files go that are dropped at a point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Below {
    /// The desktop, with its folder.
    Desktop(PathBuf),
    /// A folder's window, or a folder in it or on the desktop.
    Folder(PathBuf),
    /// Something that is no folder, or nobody knows.
    Nowhere,
}

/// Looks at this pixel of the desktop, which has its zero where the primary
/// display begins. Asks other programs, so it can take as long as they do: not
/// for a thread that has anything else to do, or uses COM in a way of its own.
pub fn below(x: i32, y: i32) -> Below {
    #[cfg(windows)]
    let found = windows::below(x, y);
    #[cfg(target_os = "linux")]
    let found = linux::below(x, y);
    #[cfg(not(any(windows, target_os = "linux")))]
    let found = Err(format!("nobody looks at {x}, {y}"));
    found.unwrap_or_else(|why| {
        tracing::warn!(why, "it is not known what is there");
        Below::Nowhere
    })
}
