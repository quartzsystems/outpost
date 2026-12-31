// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Leaving windows out of what somebody shares. What is shared leaves out all of
//! this very program by itself; the windows say so as well, for other programs
//! that capture meanwhile.

#![allow(unsafe_code)]

use std::{
    fs::{File, TryLockError},
    io,
    path::PathBuf,
    thread::sleep,
    time::Duration,
};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSView, NSWindowSharingType};

/// Another one that looks has it for a moment only.
const TRIES: u32 = 3;
const AGAIN: Duration = Duration::from_millis(5);

/// A file of whoever is logged in, which is locked while somebody shares. The
/// system unlocks it when that one ends.
fn file() -> io::Result<File> {
    let path: PathBuf = std::env::temp_dir().join("outpost-viewer-shares");
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}

/// Says to all viewers of this account that one of them shares, for as long as
/// it is there.
pub struct Sharing(#[allow(dead_code)] File);

impl Sharing {
    pub fn begin() -> Result<Self, crate::Error> {
        let file = file().and_then(|f| f.lock_shared().map(|()| f));
        file.map(Self).map_err(|e| crate::Error(e.to_string()))
    }
}

/// Whether any of them does.
pub fn is_shared() -> bool {
    let Ok(file) = file() else { return false };
    for _ in 0..TRIES {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => sleep(AGAIN),
            _ => return false,
        }
    }
    true
}

/// Leaves a window of this program out of what is captured, or no longer.
pub fn leave_out(window: isize, out: bool) -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: the address of a view of this program, which is there for as long as
    // its window, and this is the thread that windows belong to.
    let Some(view) = (unsafe { (window as *const NSView).as_ref() }) else {
        return false;
    };
    let Some(window) = view.window() else {
        return false;
    };
    window.setSharingType(if out {
        NSWindowSharingType::None
    } else {
        NSWindowSharingType::ReadOnly
    });
    true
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
