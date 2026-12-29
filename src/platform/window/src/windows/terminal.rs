// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Printing to the terminal a program with windows was started from.

use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

/// Has what is printed show there, if there is one.
pub fn use_terminal() {
    // SAFETY: takes a number; it fails where there is no terminal, or where
    // the output already goes somewhere.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}
