// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Which key of a keyboard is which for the device: by its place, as scan code
//! set 1 has them, whatever is written on it. On a Mac's keyboard Command is
//! where the Windows key is, and Option where Alt is.

use winit::keyboard::{KeyCode, PhysicalKey};

/// The key's code, and whether it is one of those with E0.
pub fn code_of(key: PhysicalKey) -> Option<(u16, bool)> {
    let PhysicalKey::Code(key) = key else {
        return None;
    };
    KEYS.iter()
        .find(|(known, ..)| *known == key)
        .map(|(_, code, extended)| (*code, *extended))
}

/// Keys that are pressed together: the code of each, and whether it has E0.
pub type Chord = &'static [(u16, bool)];

/// What desktops like to keep for themselves, to be sent by a click.
pub const CHORDS: [(&str, Chord); 5] = [
    ("Alt+Tab", &[(0x38, false), (0x0f, false)]),
    ("Windows", &[(0x5b, true)]),
    ("Windows+L", &[(0x5b, true), (0x26, false)]),
    ("Alt+F4", &[(0x38, false), (0x3e, false)]),
    ("Print Screen", &[(0x37, true)]),
];

/// Every key that is passed on.
pub const KEYS: &[(KeyCode, u16, bool)] = &[
    (KeyCode::Escape, 0x01, false),
    (KeyCode::Digit1, 0x02, false),
    (KeyCode::Digit2, 0x03, false),
    (KeyCode::Digit3, 0x04, false),
    (KeyCode::Digit4, 0x05, false),
    (KeyCode::Digit5, 0x06, false),
    (KeyCode::Digit6, 0x07, false),
    (KeyCode::Digit7, 0x08, false),
    (KeyCode::Digit8, 0x09, false),
    (KeyCode::Digit9, 0x0a, false),
    (KeyCode::Digit0, 0x0b, false),
    (KeyCode::Minus, 0x0c, false),
    (KeyCode::Equal, 0x0d, false),
    (KeyCode::Backspace, 0x0e, false),
    (KeyCode::Tab, 0x0f, false),
    (KeyCode::KeyQ, 0x10, false),
    (KeyCode::KeyW, 0x11, false),
    (KeyCode::KeyE, 0x12, false),
    (KeyCode::KeyR, 0x13, false),
    (KeyCode::KeyT, 0x14, false),
    (KeyCode::KeyY, 0x15, false),
    (KeyCode::KeyU, 0x16, false),
    (KeyCode::KeyI, 0x17, false),
    (KeyCode::KeyO, 0x18, false),
    (KeyCode::KeyP, 0x19, false),
    (KeyCode::BracketLeft, 0x1a, false),
    (KeyCode::BracketRight, 0x1b, false),
    (KeyCode::Enter, 0x1c, false),
    (KeyCode::ControlLeft, 0x1d, false),
    (KeyCode::KeyA, 0x1e, false),
    (KeyCode::KeyS, 0x1f, false),
    (KeyCode::KeyD, 0x20, false),
    (KeyCode::KeyF, 0x21, false),
    (KeyCode::KeyG, 0x22, false),
    (KeyCode::KeyH, 0x23, false),
    (KeyCode::KeyJ, 0x24, false),
    (KeyCode::KeyK, 0x25, false),
    (KeyCode::KeyL, 0x26, false),
    (KeyCode::Semicolon, 0x27, false),
    (KeyCode::Quote, 0x28, false),
    (KeyCode::Backquote, 0x29, false),
    (KeyCode::ShiftLeft, 0x2a, false),
    (KeyCode::Backslash, 0x2b, false),
    (KeyCode::KeyZ, 0x2c, false),
    (KeyCode::KeyX, 0x2d, false),
    (KeyCode::KeyC, 0x2e, false),
    (KeyCode::KeyV, 0x2f, false),
    (KeyCode::KeyB, 0x30, false),
    (KeyCode::KeyN, 0x31, false),
    (KeyCode::KeyM, 0x32, false),
    (KeyCode::Comma, 0x33, false),
    (KeyCode::Period, 0x34, false),
    (KeyCode::Slash, 0x35, false),
    (KeyCode::ShiftRight, 0x36, false),
    (KeyCode::NumpadMultiply, 0x37, false),
    (KeyCode::AltLeft, 0x38, false),
    (KeyCode::Space, 0x39, false),
    (KeyCode::CapsLock, 0x3a, false),
    (KeyCode::F1, 0x3b, false),
    (KeyCode::F2, 0x3c, false),
    (KeyCode::F3, 0x3d, false),
    (KeyCode::F4, 0x3e, false),
    (KeyCode::F5, 0x3f, false),
    (KeyCode::F6, 0x40, false),
    (KeyCode::F7, 0x41, false),
    (KeyCode::F8, 0x42, false),
    (KeyCode::F9, 0x43, false),
    (KeyCode::F10, 0x44, false),
    (KeyCode::NumLock, 0x45, false),
    (KeyCode::ScrollLock, 0x46, false),
    (KeyCode::Numpad7, 0x47, false),
    (KeyCode::Numpad8, 0x48, false),
    (KeyCode::Numpad9, 0x49, false),
    (KeyCode::NumpadSubtract, 0x4a, false),
    (KeyCode::Numpad4, 0x4b, false),
    (KeyCode::Numpad5, 0x4c, false),
    (KeyCode::Numpad6, 0x4d, false),
    (KeyCode::NumpadAdd, 0x4e, false),
    (KeyCode::Numpad1, 0x4f, false),
    (KeyCode::Numpad2, 0x50, false),
    (KeyCode::Numpad3, 0x51, false),
    (KeyCode::Numpad0, 0x52, false),
    (KeyCode::NumpadDecimal, 0x53, false),
    (KeyCode::IntlBackslash, 0x56, false),
    (KeyCode::F11, 0x57, false),
    (KeyCode::F12, 0x58, false),
    (KeyCode::NumpadEqual, 0x59, false),
    (KeyCode::F13, 0x64, false),
    (KeyCode::F14, 0x65, false),
    (KeyCode::F15, 0x66, false),
    (KeyCode::F16, 0x67, false),
    (KeyCode::F17, 0x68, false),
    (KeyCode::F18, 0x69, false),
    (KeyCode::F19, 0x6a, false),
    (KeyCode::F20, 0x6b, false),
    (KeyCode::F21, 0x6c, false),
    (KeyCode::F22, 0x6d, false),
    (KeyCode::F23, 0x6e, false),
    (KeyCode::KanaMode, 0x70, false),
    (KeyCode::Lang2, 0x71, false),
    (KeyCode::Lang1, 0x72, false),
    (KeyCode::IntlRo, 0x73, false),
    (KeyCode::F24, 0x76, false),
    (KeyCode::Convert, 0x79, false),
    (KeyCode::NonConvert, 0x7b, false),
    (KeyCode::IntlYen, 0x7d, false),
    (KeyCode::NumpadComma, 0x7e, false),
    (KeyCode::MediaTrackPrevious, 0x10, true),
    (KeyCode::MediaTrackNext, 0x19, true),
    (KeyCode::NumpadEnter, 0x1c, true),
    (KeyCode::ControlRight, 0x1d, true),
    (KeyCode::AudioVolumeMute, 0x20, true),
    (KeyCode::LaunchApp2, 0x21, true),
    (KeyCode::MediaPlayPause, 0x22, true),
    (KeyCode::MediaStop, 0x24, true),
    (KeyCode::AudioVolumeDown, 0x2e, true),
    (KeyCode::AudioVolumeUp, 0x30, true),
    (KeyCode::BrowserHome, 0x32, true),
    (KeyCode::NumpadDivide, 0x35, true),
    (KeyCode::PrintScreen, 0x37, true),
    (KeyCode::AltRight, 0x38, true),
    // It has no code of its own: Num Lock's with E0, as the device expects.
    (KeyCode::Pause, 0x45, true),
    (KeyCode::Home, 0x47, true),
    (KeyCode::ArrowUp, 0x48, true),
    (KeyCode::PageUp, 0x49, true),
    (KeyCode::ArrowLeft, 0x4b, true),
    (KeyCode::ArrowRight, 0x4d, true),
    (KeyCode::End, 0x4f, true),
    (KeyCode::ArrowDown, 0x50, true),
    (KeyCode::PageDown, 0x51, true),
    (KeyCode::Insert, 0x52, true),
    (KeyCode::Delete, 0x53, true),
    (KeyCode::SuperLeft, 0x5b, true),
    (KeyCode::SuperRight, 0x5c, true),
    (KeyCode::ContextMenu, 0x5d, true),
    (KeyCode::Power, 0x5e, true),
    (KeyCode::Sleep, 0x5f, true),
    (KeyCode::WakeUp, 0x63, true),
    (KeyCode::BrowserSearch, 0x65, true),
    (KeyCode::BrowserFavorites, 0x66, true),
    (KeyCode::BrowserRefresh, 0x67, true),
    (KeyCode::BrowserStop, 0x68, true),
    (KeyCode::BrowserForward, 0x69, true),
    (KeyCode::BrowserBack, 0x6a, true),
    (KeyCode::LaunchApp1, 0x6b, true),
    (KeyCode::LaunchMail, 0x6c, true),
    (KeyCode::MediaSelect, 0x6d, true),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn no_two_keys_are_the_same_one_there() {
        let codes: BTreeSet<_> = KEYS.iter().map(|(_, code, e)| (*code, *e)).collect();
        assert_eq!(codes.len(), KEYS.len());
        let keys: BTreeSet<_> = KEYS.iter().map(|(key, ..)| *key).collect();
        assert_eq!(keys.len(), KEYS.len());
    }

    #[test]
    fn a_macs_keys_are_those_in_the_same_place() {
        let code = |key| code_of(PhysicalKey::Code(key));
        // Command is the Windows key and Option is Alt.
        assert_eq!(code(KeyCode::SuperLeft), Some((0x5b, true)));
        assert_eq!(code(KeyCode::SuperRight), Some((0x5c, true)));
        assert_eq!(code(KeyCode::AltLeft), Some((0x38, false)));
        assert_eq!(code(KeyCode::AltRight), Some((0x38, true)));
        assert_eq!(code(KeyCode::ControlLeft), Some((0x1d, false)));
        assert_eq!(code(KeyCode::Fn), None);
    }
}
