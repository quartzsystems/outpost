// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Which key of an X server has a character, and lending it to one that no
//! keyboard has where none does.

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use x11rb::{
    protocol::xproto::{
        AtomEnum, ConnectionExt, GetKeyboardMappingReply, KeyButMask, Keycode, Keysym, PropMode,
        Window,
    },
    rust_connection::{ReplyError, RustConnection},
    wrapper::ConnectionExt as _,
};

/// No more keys than this are lent.
const MOST: usize = 24;
/// Programs look up what a key is once it is pressed: it stays so for so long.
const STAYS: Duration = Duration::from_millis(60);
/// Which keys are lent, for whoever comes after a helper that was ended.
const LENT: &[u8] = b"_OUTPOST_LENT_KEYS";
const NONE: Keysym = 0;

struct Lent {
    code: Keycode,
    symbol: Keysym,
    since: Instant,
}

/// The keys that nobody's keyboard has.
pub struct Spare {
    free: Vec<Keycode>,
    lent: Vec<Lent>,
}

/// A key to press, with Shift or without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: Keycode,
    pub shift: bool,
}

/// X's name for a character.
pub fn symbol_of(c: char) -> Option<Keysym> {
    match c {
        '\n' => Some(0xff0d),
        '\t' => Some(0xff09),
        ' '..='~' | '\u{a0}'..='\u{ff}' => Some(c.into()),
        c if c.is_control() => None,
        c => Some(0x0100_0000 | Keysym::from(c)),
    }
}

fn mapping(server: &RustConnection) -> Result<(Keycode, GetKeyboardMappingReply), ReplyError> {
    use x11rb::connection::Connection as _;
    let setup = server.setup();
    let (first, last) = (setup.min_keycode, setup.max_keycode);
    let mapping = server.get_keyboard_mapping(first, last - first + 1)?;
    Ok((first, mapping.reply()?))
}

/// Which key has this symbol, alone or with Shift, in this one of the layouts.
fn find(
    first: Keycode,
    mapping: &GetKeyboardMappingReply,
    symbol: Keysym,
    group: usize,
) -> Option<Key> {
    let columns = usize::from(mapping.keysyms_per_keycode);
    let keys = mapping.keysyms.chunks_exact(columns.max(1));
    keys.zip(first..=Keycode::MAX).find_map(|(symbols, code)| {
        // The layouts have two columns each, and one that has nothing there is
        // like the first.
        let own = symbols.get(group * 2..group * 2 + 2);
        let of = own.filter(|own| own.iter().any(|s| *s != NONE));
        let of = of.or_else(|| symbols.get(..2))?;
        let shift = of.iter().position(|s| *s == symbol)? == 1;
        Some(Key { code, shift })
    })
}

impl Spare {
    /// Takes back what was lent by somebody who could not do so any more.
    pub fn new(server: &RustConnection, root: Window) -> Result<Self, ReplyError> {
        let left = server.intern_atom(false, LENT)?.reply()?.atom;
        let before = server
            .get_property(true, root, left, AtomEnum::CARDINAL, 0, 64)?
            .reply()?;
        for code in before.value {
            server.change_keyboard_mapping(1, code, 1, &[NONE])?;
        }
        let (first, mapping) = mapping(server)?;
        let columns = usize::from(mapping.keysyms_per_keycode);
        let keys = mapping.keysyms.chunks_exact(columns.max(1));
        let free = keys
            .zip(first..=Keycode::MAX)
            .filter(|(symbols, _)| symbols.iter().all(|s| *s == NONE))
            .map(|(_, code)| code);
        let mut free: Vec<Keycode> = free.collect();
        // The last ones first: the others have names on some keyboards.
        free.reverse();
        free.truncate(MOST);
        Ok(Self {
            free,
            lent: Vec::new(),
        })
    }

    /// The key that types this character now. `None`: there is none to be had.
    pub fn key(
        &mut self,
        server: &RustConnection,
        root: Window,
        c: char,
    ) -> Result<Option<Key>, ReplyError> {
        let Some(symbol) = symbol_of(c) else {
            return Ok(None);
        };
        let state = u16::from(server.query_pointer(root)?.reply()?.mask);
        let group = usize::from(state >> 13 & 3);
        // Caps Lock would change it.
        let locked = state & u16::from(KeyButMask::LOCK) != 0 && c.is_alphabetic();
        let (first, mapping) = mapping(server)?;
        if let Some(key) = find(first, &mapping, symbol, group).filter(|_| !locked) {
            return Ok(Some(key));
        }
        if let Some(lent) = self.lent.iter_mut().find(|lent| lent.symbol == symbol) {
            lent.since = Instant::now();
            return Ok(Some(Key {
                code: lent.code,
                shift: false,
            }));
        }
        let code = if let Some(code) = self.free.pop() {
            code
        } else {
            let Some(oldest) = (0..self.lent.len()).min_by_key(|i| self.lent[*i].since) else {
                return Ok(None);
            };
            let oldest = self.lent.remove(oldest);
            sleep(STAYS.saturating_sub(oldest.since.elapsed()));
            oldest.code
        };
        // The same in both columns, or Caps Lock would find another there.
        server.change_keyboard_mapping(1, code, 2, &[symbol, symbol])?;
        self.lent.push(Lent {
            code,
            symbol,
            since: Instant::now(),
        });
        self.say(server, root)?;
        Ok(Some(Key { code, shift: false }))
    }

    fn say(&self, server: &RustConnection, root: Window) -> Result<(), ReplyError> {
        let left = server.intern_atom(false, LENT)?.reply()?.atom;
        let codes: Vec<u8> = self.lent.iter().map(|lent| lent.code).collect();
        server.change_property8(PropMode::REPLACE, root, left, AtomEnum::CARDINAL, &codes)?;
        Ok(())
    }

    /// Takes all of them back.
    pub fn end(&mut self, server: &RustConnection, root: Window) -> Result<(), ReplyError> {
        let last = self.lent.iter().map(|lent| lent.since).max();
        if let Some(last) = last {
            sleep(STAYS.saturating_sub(last.elapsed()));
        }
        for lent in self.lent.drain(..) {
            server.change_keyboard_mapping(1, lent.code, 1, &[NONE])?;
            self.free.push(lent.code);
        }
        self.say(server, root)?;
        server.sync()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn characters_have_names() {
        let named = [
            ('a', 0x61),
            ('ü', 0xfc),
            ('\n', 0xff0d),
            ('€', 0x0100_20ac),
            ('😀', 0x0101_f600),
        ];
        for (c, symbol) in named {
            assert_eq!(symbol_of(c), Some(symbol), "{c}");
        }
        assert_eq!(symbol_of('\r'), None);
    }

    #[test]
    fn the_key_is_that_of_the_layout_in_use() {
        // y and z change places in the second one, and Tab is in both.
        let keysyms = [
            [0x79, 0x59, 0x7a, 0x5a],
            [0x7a, 0x5a, 0x79, 0x59],
            [0xff09, 0, 0, 0],
        ];
        let mapping = GetKeyboardMappingReply {
            keysyms_per_keycode: 4,
            sequence: 0,
            keysyms: keysyms.concat(),
        };
        let key = |symbol, group| find(20, &mapping, symbol, group);
        let at = |code, shift| Some(Key { code, shift });
        assert_eq!(key(0x79, 0), at(20, false));
        assert_eq!(key(0x79, 1), at(21, false));
        assert_eq!(key(0x5a, 0), at(21, true));
        assert_eq!(key(0xff09, 1), at(22, false));
        assert_eq!(key(0x61, 0), None);
    }
}
