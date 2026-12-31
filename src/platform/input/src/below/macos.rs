// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is at a point of a Mac's desktop, as the Finder says.

use std::path::{Path, PathBuf};

use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;

use super::Below;
use crate::macos::{ax::Element, may_act};

/// Nothing is nested deeper.
const DEEPEST: usize = 24;

fn is_finder(process: i32) -> bool {
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(process);
    let name = app.and_then(|a| a.bundleIdentifier());
    name.is_some_and(|n| n.to_string() == "com.apple.finder")
}

/// A folder as people see it: a program is one as well, which nobody drops
/// anything into.
fn is_folder(path: &Path) -> bool {
    let name = NSString::from_str(&path.to_string_lossy());
    path.is_dir() && !NSWorkspace::sharedWorkspace().isFilePackageAtPath(&name)
}

pub fn below(x: i32, y: i32) -> Result<Below, String> {
    if !may_act() {
        return Err("Accessibility is not allowed".into());
    }
    let places = capture::places().map_err(|e| e.to_string())?;
    let place = capture::Place::of_pixel(&places, x, y).ok_or("there is no display")?;
    let (x, y) = place.point(x, y);
    let Some(found) = Element::at(x, y) else {
        return Ok(Below::Nowhere);
    };
    if !found.process().is_some_and(is_finder) {
        return Ok(Below::Nowhere);
    }
    // From what is there outwards: an entry, the list it is in, the window.
    let mut at = found;
    for _ in 0..DEEPEST {
        if let Some(folder) = at.file("AXURL").filter(|f| is_folder(f)) {
            return Ok(Below::Folder(folder));
        }
        let role = at.text("AXRole");
        match role.as_deref() {
            Some("AXWindow") => {
                let shows = at.file("AXDocument").filter(|f| is_folder(f));
                return Ok(shows.map_or(Below::Nowhere, Below::Folder));
            }
            // The desktop is in no window.
            Some("AXApplication") => return Ok(desktop().map_or(Below::Nowhere, Below::Desktop)),
            Some("AXMenuBar" | "AXMenu") => return Ok(Below::Nowhere),
            _ => {}
        }
        match at.element("AXParent") {
            Some(parent) => at = parent,
            None => break,
        }
    }
    Ok(Below::Nowhere)
}

fn desktop() -> Option<PathBuf> {
    let desktop = std::env::home_dir()?.join("Desktop");
    desktop.is_dir().then_some(desktop)
}
