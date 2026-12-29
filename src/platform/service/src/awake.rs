// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeping a device from going to sleep and its screen on.

#![allow(unsafe_code)]

use std::{io, sync::mpsc, thread};

use windows_sys::Win32::System::Power::{
    CallNtPowerInformation, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    SetThreadExecutionState, SystemExecutionState,
};

/// The device stays awake for as long as this is there. Windows holds it to
/// the thread that asked, so that nothing is left of it when the process ends.
pub struct Awake {
    _end: mpsc::Sender<()>,
}

impl Awake {
    pub fn new() -> io::Result<Self> {
        let (end, ended) = mpsc::channel::<()>();
        let (say, said) = mpsc::channel();
        thread::Builder::new().spawn(move || {
            // SAFETY: takes flags and returns those before, or 0.
            let before = unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
            };
            let _ = say.send(before != 0);
            // Until the other end is dropped; the thread's end undoes it.
            let _ = ended.recv();
        })?;
        match said.recv() {
            Ok(true) => Ok(Self { _end: end }),
            _ => Err(io::Error::other("Windows did not take it")),
        }
    }
}

/// Whether anybody at all keeps this device and its screen on now. `None` if
/// Windows does not say.
pub fn is_kept() -> Option<bool> {
    let mut state = 0u32;
    // SAFETY: nothing goes in, and the out-pointer is to a live number of the
    // size that is said.
    let status = unsafe {
        CallNtPowerInformation(
            SystemExecutionState,
            std::ptr::null(),
            0,
            (&raw mut state).cast(),
            4,
        )
    };
    let both = ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED;
    (status == 0).then_some(state & both == both)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// This does nothing to anybody's computer but keep it on for a moment.
    #[test]
    fn it_is_kept_awake_for_as_long_as_that_is_wanted() {
        let before = is_kept().unwrap();
        let awake = Awake::new().unwrap();
        assert_eq!(is_kept(), Some(true));
        drop(awake);
        if before {
            // Somebody else does, too.
            return;
        }
        for _ in 0..200 {
            if is_kept() == Some(false) {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it is still kept awake");
    }
}
