// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What macOS calls the keys.

/// macOS' number for the key at this place, which is scan code set 1,
/// `extended` with E0. `None`: it knows none there. Command is where the Windows
/// key is, and Option where Alt is.
#[allow(clippy::too_many_lines)]
pub fn key_code(code: u16, extended: bool) -> Option<u16> {
    /// From Escape to the point of the number pad.
    const ROWS: [u16; 0x53] = [
        // Escape, the digits, minus, equals and backspace.
        0x35, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1a, 0x1c, 0x19, 0x1d, 0x1b, 0x18, 0x33,
        // Tab to Enter.
        0x30, 0x0c, 0x0d, 0x0e, 0x0f, 0x11, 0x10, 0x20, 0x22, 0x1f, 0x23, 0x21, 0x1e, 0x24,
        // The left Ctrl, A to the key left of 1.
        0x3b, 0x00, 0x01, 0x02, 0x03, 0x05, 0x04, 0x26, 0x28, 0x25, 0x29, 0x27, 0x32,
        // Shift, the backslash, Z to the right Shift.
        0x38, 0x2a, 0x06, 0x07, 0x08, 0x09, 0x0b, 0x2d, 0x2e, 0x2b, 0x2f, 0x2c, 0x3c,
        // The pad's star, Alt, the space bar and Caps Lock.
        0x43, 0x3a, 0x31, 0x39, //
        // F1 to F10.
        0x7a, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6d,
        // Num Lock is Clear there, and Scroll Lock is F14.
        0x47, 0x6b, //
        // The pad: 7 8 9 - 4 5 6 + 1 2 3 0 and the point.
        0x59, 0x5b, 0x5c, 0x4e, 0x56, 0x57, 0x58, 0x45, 0x53, 0x54, 0x55, 0x52, 0x41,
    ];
    let at = code.checked_sub(1).filter(|_| !extended);
    if let Some(key) = at.and_then(|at| ROWS.get(usize::from(at))) {
        return Some(*key);
    }
    Some(match (extended, code) {
        // The one beside the left Shift.
        (false, 0x56) => 0x0a,
        (false, 0x57) => 0x67,
        (false, 0x58) => 0x6f,
        (false, 0x59) => 0x51,
        // F13 to F20.
        (false, 0x64) => 0x69,
        (false, 0x65) => 0x6b,
        (false, 0x66) => 0x71,
        (false, 0x67) => 0x6a,
        (false, 0x68) => 0x40,
        (false, 0x69) => 0x4f,
        (false, 0x6a) => 0x50,
        (false, 0x6b) => 0x5a,
        // Japanese keyboards: Kana and Eisu have other names on others.
        (false, 0x70 | 0x72) => 0x68,
        (false, 0x71 | 0x7b) => 0x66,
        (false, 0x73) => 0x5e,
        (false, 0x7d) => 0x5d,
        (false, 0x7e) => 0x5f,
        (true, 0x1c) => 0x4c,
        (true, 0x1d) => 0x3e,
        (true, 0x20) => 0x4a,
        (true, 0x2e) => 0x49,
        (true, 0x30) => 0x48,
        (true, 0x35) => 0x4b,
        // Print Screen is F13 there, and Pause F15.
        (true, 0x37) => 0x69,
        (true, 0x45) => 0x71,
        (true, 0x38) => 0x3d,
        (true, 0x47) => 0x73,
        (true, 0x48) => 0x7e,
        (true, 0x49) => 0x74,
        (true, 0x4b) => 0x7b,
        (true, 0x4d) => 0x7c,
        (true, 0x4f) => 0x77,
        (true, 0x50) => 0x7d,
        (true, 0x51) => 0x79,
        // Insert is Help there.
        (true, 0x52) => 0x72,
        (true, 0x53) => 0x75,
        (true, 0x5b) => 0x37,
        (true, 0x5c) => 0x36,
        (true, 0x5d) => 0x6e,
        _ => return None,
    })
}

/// The place of a key that macOS calls so, as [`key_code`] has it. Where that
/// has two for one, it is the one with that name on a Mac's keyboard.
pub fn scan_code(key: u16) -> Option<(u16, bool)> {
    let all = [false, true].into_iter();
    let mut all = all.flat_map(|extended| (1..0x80).map(move |code| (code, extended)));
    all.find(|(code, extended)| {
        key_code(*code, *extended) == Some(key) && !LACKS.contains(&(*code, *extended))
    })
}

/// What a Mac's keyboard has another key for, or none: Scroll Lock, Print Screen
/// and Pause, and Kana and Eisu as they are called elsewhere.
const LACKS: [(u16, bool); 5] = [
    (0x46, false),
    (0x70, false),
    (0x7b, false),
    (0x37, true),
    (0x45, true),
];

/// What a key adds to all others while it is held: what it is, and which of the
/// two that are it.
pub fn adds(key: u16) -> u64 {
    match key {
        0x38 => 0x2_0002,
        0x3c => 0x2_0004,
        0x3b => 0x4_0001,
        0x3e => 0x4_2000,
        0x3a => 0x8_0020,
        0x3d => 0x8_0040,
        0x37 => 0x10_0008,
        0x36 => 0x10_0010,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_by_their_place() {
        let known = [
            ((0x01, false), 0x35), // Escape
            ((0x1e, false), 0x00), // A
            ((0x10, false), 0x0c), // Q
            ((0x2c, false), 0x06), // Z
            ((0x31, false), 0x2d), // N
            ((0x35, false), 0x2c), // /
            ((0x1c, false), 0x24), // Return
            ((0x39, false), 0x31), // the space bar
            ((0x29, false), 0x32), // the one left of 1
            ((0x3b, false), 0x7a), // F1
            ((0x44, false), 0x6d), // F10
            ((0x58, false), 0x6f), // F12
            ((0x47, false), 0x59), // 7 on the pad
            ((0x53, false), 0x41), // its point
            ((0x5b, true), 0x37),  // Command
            ((0x38, false), 0x3a), // Option
            ((0x38, true), 0x3d),  // the right one
            ((0x1d, true), 0x3e),  // the right Control
            ((0x53, true), 0x75),  // Delete, forwards
        ];
        for ((code, extended), key) in known {
            assert_eq!(key_code(code, extended), Some(key), "{code:x} {extended}");
        }
        assert_eq!(key_code(0, false), None);
        assert_eq!(key_code(0x54, false), None);
        assert_eq!(key_code(0x01, true), None);
    }

    #[test]
    fn only_what_a_mac_lacks_shares_a_key() {
        let mut all = std::collections::BTreeMap::new();
        for extended in [false, true] {
            for code in 0..0x80 {
                if let Some(key) = key_code(code, extended)
                    && let Some(other) = all.insert(key, (code, extended))
                {
                    assert!(
                        LACKS.contains(&other) || LACKS.contains(&(code, extended)),
                        "{key:x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_macs_keys_go_where_they_are() {
        for (key, place) in [
            (0x00, (0x1e, false)),
            (0x37, (0x5b, true)),
            (0x3a, (0x38, false)),
            (0x7e, (0x48, true)),
            (0x69, (0x64, false)), // F13
            (0x71, (0x66, false)), // F15
            (0x68, (0x72, false)), // Kana
        ] {
            assert_eq!(scan_code(key), Some(place), "{key:x}");
        }
        // Fn is for the keyboard itself.
        assert_eq!(scan_code(0x3f), None);
    }

    #[test]
    fn keys_that_change_others_say_so() {
        for (code, extended, flag) in [
            (0x2a, false, 0x2_0000),
            (0x36, false, 0x2_0000),
            (0x1d, true, 0x4_0000),
            (0x38, false, 0x8_0000),
            (0x5b, true, 0x10_0000),
        ] {
            assert_eq!(adds(key_code(code, extended).unwrap_or(0)) & !0xffff, flag);
        }
        assert_eq!(adds(0), 0);
    }
}
