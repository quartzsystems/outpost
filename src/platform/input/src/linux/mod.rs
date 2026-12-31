// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Mouse and keyboard of a Linux desktop.

mod codes;
mod guard;
mod keyboard;
mod x11;

pub use self::{guard::can_block, x11::X11};
