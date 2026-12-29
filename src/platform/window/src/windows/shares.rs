// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! While somebody shares their screen from one of Outpost's viewers, the
//! windows of all of them are left out of what is captured: else the device's
//! picture would be in what is shown to it.

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    System::Threading::{CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE},
    UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE},
};

/// There while anybody in this logon session shares; Windows takes it away
/// with the last program that holds it.
const NAME: &str = "Local\\OutpostViewerShares\0";

fn name() -> Vec<u16> {
    NAME.encode_utf16().collect()
}

struct Event(HANDLE);

// SAFETY: a handle may be used and closed by any thread.
unsafe impl Send for Event {}
// SAFETY: nothing is done with it but to close it.
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: it was opened, and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Says to all viewers of this logon session that one of them shares, for as
/// long as it is there.
pub struct Sharing(#[allow(dead_code)] Event);

impl Sharing {
    pub fn begin() -> Result<Self, crate::Error> {
        // SAFETY: the name ends with a zero and is live during the call.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, name().as_ptr()) };
        if event.is_null() {
            return Err(crate::Error(std::io::Error::last_os_error().to_string()));
        }
        Ok(Self(Event(event)))
    }
}

/// Whether any of them does.
pub fn is_shared() -> bool {
    // SAFETY: the name ends with a zero and is live during the call.
    let event = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name().as_ptr()) };
    (!event.is_null()).then(|| Event(event)).is_some()
}

/// Leaves a window of this program out of what is captured, or no longer.
pub fn leave_out(window: isize, out: bool) -> bool {
    let affinity = if out {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: only sets a value on a window, if it is one of ours.
    unsafe { SetWindowDisplayAffinity(window as HWND, affinity) != 0 }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn all_know_for_as_long_as_somebody_shares() {
        assert!(!is_shared());
        let (one, other) = (Sharing::begin().unwrap(), Sharing::begin().unwrap());
        assert!(is_shared());
        drop(one);
        assert!(is_shared());
        drop(other);
        assert!(!is_shared());
    }
}
