// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What Linux calls the keys.

/// Linux' number for the key at this place, which is scan code set 1,
/// `extended` with E0. `None`: it knows none there.
pub fn key_code(code: u16, extended: bool) -> Option<u16> {
    // It began with the numbers of that very set.
    if !extended && matches!(code, 0x01..=0x53 | 0x56..=0x58) {
        return Some(code);
    }
    Some(match (extended, code) {
        (false, 0x59) => 117,
        (false, 0x64..=0x6e) => code - 0x64 + 183,
        (false, 0x76) => 194,
        // Japanese and Korean keyboards.
        (false, 0x70) => 93,
        (false, 0x71) => 123,
        (false, 0x72) => 122,
        (false, 0x73) => 89,
        (false, 0x79) => 92,
        (false, 0x7b) => 94,
        (false, 0x7d) => 124,
        (false, 0x7e) => 121,
        (true, 0x10) => 165,
        (true, 0x19) => 163,
        (true, 0x1c) => 96,
        (true, 0x1d) => 97,
        (true, 0x20) => 113,
        (true, 0x21) => 140,
        (true, 0x22) => 164,
        (true, 0x24) => 166,
        (true, 0x2e) => 114,
        (true, 0x30) => 115,
        (true, 0x32) => 172,
        (true, 0x35) => 98,
        (true, 0x37) => 99,
        (true, 0x38) => 100,
        // Pause: see `KeyChanged`.
        (true, 0x45) => 119,
        (true, 0x47..=0x49) => code - 0x47 + 102,
        (true, 0x4b) => 105,
        (true, 0x4d) => 106,
        (true, 0x4f..=0x53) => code - 0x4f + 107,
        (true, 0x5b..=0x5d) => code - 0x5b + 125,
        (true, 0x5e) => 116,
        (true, 0x5f) => 142,
        (true, 0x63) => 143,
        (true, 0x65) => 217,
        (true, 0x66) => 156,
        (true, 0x67) => 173,
        (true, 0x68) => 128,
        (true, 0x69) => 159,
        (true, 0x6a) => 158,
        (true, 0x6b) => 157,
        (true, 0x6c) => 155,
        (true, 0x6d) => 226,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_by_their_place() {
        let known = [
            ((0x1e, false), 30),  // A
            ((0x2b, false), 43),  // \
            ((0x56, false), 86),  // the one beside the left Shift
            ((0x58, false), 88),  // F12
            ((0x45, false), 69),  // Num Lock
            ((0x45, true), 119),  // Pause
            ((0x1d, true), 97),   // right Ctrl
            ((0x38, true), 100),  // AltGr
            ((0x48, true), 103),  // up
            ((0x49, true), 104),  // Page Up
            ((0x4f, true), 107),  // End
            ((0x53, true), 111),  // Delete
            ((0x5b, true), 125),  // Windows
            ((0x5d, true), 127),  // the menu's
            ((0x6e, false), 193), // F23
        ];
        for ((code, extended), linux) in known {
            assert_eq!(key_code(code, extended), Some(linux), "{code:x} {extended}");
        }
        assert_eq!(key_code(0x54, false), None);
        assert_eq!(key_code(0x01, true), None);
    }

    #[test]
    fn no_two_places_are_one_key() {
        let mut all = std::collections::BTreeSet::new();
        for extended in [false, true] {
            for key in (0..0x80).filter_map(|code| key_code(code, extended)) {
                assert!(all.insert(key), "{key}");
            }
        }
    }
}
