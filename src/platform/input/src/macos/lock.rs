// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Locking the screen: Control+Command+Q, which macOS has for it in every
//! program.

use std::ffi::c_void;

use dispatch2::run_on_main;
use objc2_core_foundation::{CFData, CFRetained, CFString, CFType};

use super::{Mac, NOT_ALLOWED, may_act};
use crate::Error;

const CONTROL: u16 = 0x3b;
const COMMAND: u16 = 0x37;
/// The key that is Q on most keyboards.
const MOSTLY_Q: u16 = 0x0c;
/// `cmdKey`, as it is given to `UCKeyTranslate`.
const WITH_COMMAND: u32 = 1;
const NO_DEAD_KEYS: u32 = 1;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut CFType;
    fn TISGetInputSourceProperty(source: *const CFType, key: *const CFString) -> *mut c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const u8,
        key: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead: *mut u32,
        room: usize,
        length: *mut usize,
        text: *mut u16,
    ) -> i32;
}

/// The key that types this letter with Command held, in the layout that is
/// chosen. The system answers this only on the first thread.
fn key_of(letter: char) -> Option<u16> {
    // SAFETY: it gives an object that is ours to release, or null.
    let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    // SAFETY: as above.
    let source = unsafe { CFRetained::from_raw(std::ptr::NonNull::new(source)?) };
    // SAFETY: both are live; the data belongs to the source, which outlives it.
    let layout = unsafe {
        let data = TISGetInputSourceProperty(&raw const *source, kTISPropertyUnicodeKeyLayoutData);
        data.cast::<CFData>().as_ref()?
    };
    // SAFETY: only takes and gives a number.
    let keyboard = u32::from(unsafe { LMGetKbdType() });
    (0..0x7f).find(|key| {
        let (mut dead, mut length, mut text) = (0, 0, [0; 4]);
        // SAFETY: the layout is live and whole, and as much is written as there
        // is said to be room for.
        let failed = unsafe {
            UCKeyTranslate(
                layout.byte_ptr(),
                *key,
                0,
                WITH_COMMAND,
                keyboard,
                NO_DEAD_KEYS,
                &raw mut dead,
                text.len(),
                &raw mut length,
                text.as_mut_ptr(),
            )
        };
        failed == 0 && length == 1 && u32::from(text[0]) == u32::from(letter)
    })
}

/// Locks the screen of whoever is signed in here. Needs `capture::run_app`.
pub fn lock_screen() -> Result<(), Error> {
    if !may_act() {
        return Err(Error(NOT_ALLOWED.into()));
    }
    let q = run_on_main(|_| key_of('q')).unwrap_or(MOSTLY_Q);
    let mut mac = Mac::with(0);
    let keys = [CONTROL, COMMAND, q];
    let mut pressed = Ok(());
    for key in keys {
        pressed = pressed.and(mac.key(key, true));
    }
    for key in keys.iter().rev() {
        pressed = mac.key(*key, false).and(pressed);
    }
    pressed
}
