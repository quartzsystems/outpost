// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The desktop that has the input: people work on one, sign in and unlock on
//! another, and are asked for permission on that as well. Whoever wants to see
//! it, or to type into it, has to be on it, thread by thread.

#![allow(unsafe_code)]

use std::{cell::RefCell, io};

use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, HDESK, OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};

/// Everything a desktop allows.
const GENERIC_ALL: u32 = 0x1000_0000;

struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: it was opened, and is closed once. While a thread is on it
        // this fails, which leaves it open until the process ends.
        unsafe { CloseDesktop(self.handle) };
    }
}

thread_local! {
    static ON: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}

fn input_desktop() -> io::Result<Desktop> {
    // SAFETY: takes numbers and returns a handle.
    let handle = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut desktop = Desktop {
        handle,
        name: vec![0; 64],
    };
    let mut needed = 0;
    // SAFETY: the handle is open, and the buffer is as large as is said.
    let ok = unsafe {
        GetUserObjectInformationW(
            desktop.handle.cast(),
            UOI_NAME,
            desktop.name.as_mut_ptr().cast(),
            128,
            &raw mut needed,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(desktop)
}

/// Moves this thread to the desktop that has the input, if it is on another;
/// whether it was. The thread must have no windows.
pub fn follow() -> io::Result<bool> {
    let desktop = input_desktop()?;
    ON.with_borrow_mut(|on| {
        if on.as_ref().is_some_and(|d| d.name == desktop.name) {
            return Ok(false);
        }
        // SAFETY: the handle is open, and stays so for as long as the thread
        // is on it: it is kept until after the next one is set.
        if unsafe { SetThreadDesktop(desktop.handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        *on = Some(desktop);
        Ok(true)
    })
}

/// Whether another desktop has the input now than the one this thread is on. A
/// thread that has windows cannot follow, but it can ask.
pub fn has_moved() -> io::Result<bool> {
    let desktop = input_desktop()?;
    Ok(ON.with_borrow(|on| on.as_ref().is_some_and(|d| d.name != desktop.name)))
}

/// Has this process see pixels as they are, whatever the scale people have
/// set. Before anything else that has to do with the screen.
pub fn see_pixels() {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    // SAFETY: takes one of the values made for it. It fails if that was
    // settled before, by the program's manifest, which is as good.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}
