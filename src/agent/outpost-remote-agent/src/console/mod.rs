// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit of the system this runs on.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod program;
#[cfg(target_os = "linux")]
mod tokens;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{Console, Screen, kit};
#[cfg(target_os = "macos")]
pub use macos::{Console, Screen, helper, kit};
#[cfg(windows)]
pub use windows::{Console, Screen, kit};

use capture::panel::{Card, Panel};

use crate::kit::{Pressed, Showing};

/// A window of the desktop this program is in.
fn panel(card: Card, pressed: Pressed) -> Result<Box<dyn Showing>, String> {
    let panel = Panel::open(card, pressed).map_err(|e| e.to_string())?;
    Ok(Box::new(panel))
}

impl Showing for Panel {
    fn rest(&self, rests: bool) {
        self.rest(rests);
    }
}
