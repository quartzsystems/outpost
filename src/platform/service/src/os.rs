// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What only a call to Windows itself can tell.

#![allow(unsafe_code)]

use std::{ptr, time::Duration};

use windows_sys::Win32::System::{
    RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTSFreeMemory, WTSGetActiveConsoleSessionId,
        WTSQuerySessionInformationW, WTSUserName,
    },
    SystemInformation::GetTickCount64,
};

/// The account name of the user signed in at the console, if there is one.
pub fn console_user() -> Option<String> {
    // SAFETY: takes nothing and returns a number.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut text: *mut u16 = ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: both out-pointers are to live variables of the types the call
    // writes; it touches nothing else of ours.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            WTSUserName,
            &raw mut text,
            &raw mut bytes,
        )
    };
    if ok == 0 || text.is_null() {
        return None;
    }
    // The size counts the terminating zero.
    let units = (bytes as usize / 2).saturating_sub(1);
    // SAFETY: on success `text` points to `bytes` bytes of UTF-16 that stay
    // until they are freed below, and `units` is no more than those.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, units) });
    // SAFETY: `text` came from WTSQuerySessionInformationW, is freed once and
    // not used again.
    unsafe { WTSFreeMemory(text.cast()) };
    Some(name).filter(|n| !n.is_empty())
}

/// How long ago the system started.
pub fn uptime() -> Duration {
    // SAFETY: takes nothing and returns a number.
    Duration::from_millis(unsafe { GetTickCount64() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_has_been_up_for_a_while() {
        assert!(uptime() > Duration::from_secs(1));
        // Whoever it is, it is not nonsense.
        assert!(console_user().is_none_or(|u| !u.contains('\0')));
    }
}
