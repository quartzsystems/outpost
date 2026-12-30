// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where windows and the pointer are. Those of another program are for tests
//! that use one by hand.

use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
            GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        },
    },
    core::BOOL,
};

/// Where the pointer is in this window's content, in pixels.
pub fn pointer_in(window: isize) -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: pointers to a live variable; the window is only a number to
    // these, and fails them once it is gone.
    let known = unsafe {
        GetCursorPos(&raw mut at) != 0 && ScreenToClient(window as HWND, &raw mut at) != 0
    };
    known.then_some((at.x, at.y))
}

/// A window as people see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    handle: isize,
    pub title: String,
    pub class: String,
    pub process: u32,
    /// Its content, in pixels of the desktop.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// It has the keyboard.
    pub in_front: bool,
}

unsafe extern "system" fn each(window: HWND, all: LPARAM) -> BOOL {
    // SAFETY: `windows_of` passes a live vector, and nothing else uses it until
    // it returns.
    let all = unsafe { &mut *(all as *mut Vec<HWND>) };
    all.push(window);
    1
}

fn about(window: HWND) -> Found {
    let (mut class, mut title) = ([0u16; 128], [0u16; 256]);
    let (mut at, mut size, mut process) = (POINT::default(), RECT::default(), 0);
    // SAFETY: plain calls with pointers to live variables and the lengths of
    // the buffers. With a window that is gone they do nothing.
    let (class_length, title_length, in_front) = unsafe {
        GetWindowThreadProcessId(window, &raw mut process);
        GetClientRect(window, &raw mut size);
        ClientToScreen(window, &raw mut at);
        (
            GetClassNameW(window, class.as_mut_ptr(), 128),
            GetWindowTextW(window, title.as_mut_ptr(), 256),
            GetForegroundWindow() == window,
        )
    };
    let text = |all: &[u16], length: i32| {
        String::from_utf16_lossy(&all[..usize::try_from(length).unwrap_or(0)])
    };
    Found {
        handle: window as isize,
        title: text(&title, title_length),
        class: text(&class, class_length),
        process,
        x: at.x,
        y: at.y,
        width: size.right,
        height: size.bottom,
        in_front,
    }
}

/// The visible windows of a process, the topmost first.
pub fn windows_of(process: u32) -> Vec<Found> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `each` has the type it needs, and gets a vector that lives until
    // this returns.
    unsafe { EnumWindows(Some(each), (&raw mut all) as LPARAM) };
    // SAFETY: takes a handle and returns yes or no.
    all.retain(|w| unsafe { IsWindowVisible(*w) } != 0);
    all.into_iter()
        .map(about)
        .filter(|w| w.process == process)
        .collect()
}

impl Found {
    /// Puts it before all others for good, and there if a place is given: from
    /// the left, from the top, wide and high.
    pub fn put(&self, place: Option<(i32, i32, i32, i32)>) -> bool {
        let (x, y, width, height) = place.unwrap_or_default();
        let as_it_is = SWP_NOMOVE | SWP_NOSIZE;
        let how = SWP_NOACTIVATE | if place.is_none() { as_it_is } else { 0 };
        let window = self.handle as HWND;
        // SAFETY: takes numbers, and fails with a window that is gone.
        unsafe { SetWindowPos(window, HWND_TOPMOST, x, y, width, height, how) != 0 }
    }
}

/// The one that has the keyboard, whosever it is.
pub fn in_front() -> Option<Found> {
    // SAFETY: takes nothing and returns a handle.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_null()).then(|| about(window))
}
