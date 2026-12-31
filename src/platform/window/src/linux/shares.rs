// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! No desktop of Linux leaves a program's windows out of what is captured: what
//! is shared shows them as well.

/// As on systems where all viewers have to know.
pub struct Sharing;

impl Sharing {
    pub fn begin() -> Result<Self, crate::Error> {
        Ok(Self)
    }
}

pub fn is_shared() -> bool {
    false
}

/// There is nothing to do, so nothing fails.
pub fn leave_out(_window: isize, _out: bool) -> bool {
    true
}
