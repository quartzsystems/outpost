// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

//! What can be typed at a Wayland desktop: it knows characters by the names
//! that its keyboard's layouts have for them, and drops the others without a
//! word.

use std::{collections::HashMap, ffi::CString, fs::File, io::Read as _, ptr};

use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_keyboard::{self, KeymapFormat, WlKeyboard},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
    },
};
use xkbcommon_dl::{
    XkbCommon, xkb_context_flags, xkb_keymap_compile_flags, xkb_keymap_format, xkbcommon_option,
};

/// Alone, with Shift, and with AltGr: a desktop presses no more than that.
const LEVELS: u32 = 3;
/// No layout is as large.
const MOST: u64 = 4 << 20;

/// The desktop's name for each character that can be typed there. `None` where
/// it does not say.
pub fn characters() -> Option<HashMap<char, u32>> {
    let text = keymap()?;
    read(xkbcommon_option()?, &text)
}

#[derive(Default)]
struct Desk {
    keymap: Option<Vec<u8>>,
}

fn keymap() -> Option<CString> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Desk>(&connection).ok()?;
    let on = queue.handle();
    let seat: WlSeat = globals.bind(&on, 1..=5, ()).ok()?;
    let keyboard = seat.get_keyboard(&on, ());
    let mut desk = Desk::default();
    queue.roundtrip(&mut desk).ok()?;
    if keyboard.version() >= 3 {
        keyboard.release();
    }
    let mut text = desk.keymap?;
    text.truncate(text.iter().position(|b| *b == 0).unwrap_or(text.len()));
    CString::new(text).ok()
}

/// Of all layouts there are: which of them is in use is said to nobody whose
/// windows do not have the keyboard.
fn read(xkb: &XkbCommon, text: &CString) -> Option<HashMap<char, u32>> {
    let mut all = HashMap::new();
    // SAFETY: each function gets what the ones before it have made and what is
    // still there, and that is given back once, at the end. The text ends with a
    // zero, and is copied. A key's symbols stay for as long as the keymap, and
    // are as many as was said.
    unsafe {
        let context = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_DEFAULT_INCLUDES);
        if context.is_null() {
            return None;
        }
        let keymap = (xkb.xkb_keymap_new_from_string)(
            context,
            text.as_ptr(),
            xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
            xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
        );
        if !keymap.is_null() {
            let first = (xkb.xkb_keymap_min_keycode)(keymap);
            let last = (xkb.xkb_keymap_max_keycode)(keymap);
            for level in 0..LEVELS {
                for key in first..=last {
                    for layout in 0..(xkb.xkb_keymap_num_layouts_for_key)(keymap, key) {
                        let mut symbols = ptr::null();
                        // One that has fewer levels has nothing there.
                        let count = (xkb.xkb_keymap_key_get_syms_by_level)(
                            keymap,
                            key,
                            layout,
                            level,
                            &raw mut symbols,
                        );
                        if count == 1 && !symbols.is_null() {
                            let symbol = *symbols;
                            let c = char::from_u32((xkb.xkb_keysym_to_utf32)(symbol));
                            if let Some(c) = c.filter(|c| !c.is_control()) {
                                all.entry(c).or_insert(symbol);
                            }
                        }
                    }
                }
            }
            (xkb.xkb_keymap_unref)(keymap);
        }
        (xkb.xkb_context_unref)(context);
    }
    (!all.is_empty()).then_some(all)
}

impl Dispatch<WlKeyboard, ()> for Desk {
    fn event(
        desk: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            // Several programs have the same file, and its place in it is one
            // that they share: it is read from the beginning by its number.
            let mut text = Vec::new();
            let from = File::open(format!(
                "/proc/self/fd/{}",
                std::os::fd::AsRawFd::as_raw_fd(&fd)
            ));
            let read = from.and_then(|f| f.take(MOST.min(size.into())).read_to_end(&mut text));
            desk.keymap = read.is_ok().then_some(text);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Desk {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for Desk {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn characters_have_the_names_of_their_layout() {
        let Some(xkb) = xkbcommon_option() else {
            eprintln!("skipped: there is no libxkbcommon");
            return;
        };
        let keymap = r#"xkb_keymap {
            xkb_keycodes "k" { minimum = 8; maximum = 255; <AD03> = 26; <AC11> = 48; };
            xkb_types "t" {
                virtual_modifiers LevelThree;
                type "FOUR_LEVEL" {
                    modifiers = Shift+LevelThree;
                    map[Shift] = Level2; map[LevelThree] = Level3;
                    map[Shift+LevelThree] = Level4;
                    level_name[Level1] = "1"; level_name[Level2] = "2";
                    level_name[Level3] = "3"; level_name[Level4] = "4";
                };
            };
            xkb_compatibility "c" { };
            xkb_symbols "s" {
                key <AD03> { type = "FOUR_LEVEL", [ e, E, EuroSign, cent ] };
                key <AC11> { type = "FOUR_LEVEL", [ adiaeresis, Adiaeresis ] };
            };
        };"#;
        let all = read(xkb, &CString::new(keymap).unwrap()).unwrap();
        assert_eq!(all.get(&'E'), Some(&0x45));
        assert_eq!(all.get(&'ä'), Some(&0xe4));
        assert_eq!(all.get(&'€'), Some(&0x20ac));
        // No desktop presses two keys for one.
        assert_eq!(all.get(&'¢'), None);
        assert_eq!(all.get(&'ß'), None);
        assert!(read(xkb, &CString::new("no keymap").unwrap()).is_none());
    }
}
