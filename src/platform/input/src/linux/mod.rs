// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Mouse and keyboard of a Linux desktop.

mod codes;
mod guard;
mod keyboard;
mod layout;
mod portal;
mod x11;

pub use self::{guard::can_block, portal::Through, x11::X11};

/// One notch of a wheel.
const NOTCH: i32 = 120;

/// How many whole notches a wheel has turned with this, and keeps the rest.
fn whole(turned: &mut i32, by: i32) -> i32 {
    // Back again at once, without what is left from the other way.
    if by.signum() * turned.signum() < 0 {
        *turned = 0;
    }
    *turned += by;
    let count = *turned / NOTCH;
    *turned %= NOTCH;
    count
}
