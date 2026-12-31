// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer's window needs of the system beyond what a window has
//! anywhere: every key while it shows a device, and decoded pictures without
//! a way through memory.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};

#[cfg(target_os = "linux")]
pub use linux::{
    find::{Found, in_front, pointer_in, windows_of},
    keyboard::Keyboard,
    open::{open_address, reveal},
    print::print,
    shares::{Sharing, is_shared, leave_out},
};
#[cfg(target_os = "macos")]
pub use macos::{
    address::on_address,
    find::{Found, in_front, pointer_in, windows_of},
    keyboard::Keyboard,
    open::{open_address, reveal},
    print::print,
    shares::{Sharing, is_shared, leave_out},
};
#[cfg(windows)]
pub use windows::{
    find::{Found, in_front, pointer_in, windows_of},
    keyboard::Keyboard,
    open::{open_address, reveal},
    pictures::{Opener, Writer, share},
    print::print,
    shares::{Sharing, is_shared, leave_out},
    terminal::use_terminal,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// What a window is on.
pub type Display = Box<dyn HasDisplayHandle + Send>;

/// Whether all keys come to a window as they do to any program's, and
/// [`Keyboard`] has only those that the desktop would keep. If not, it tells of
/// all of them.
pub const KEYS_COME_TO_WINDOWS: bool = cfg!(target_os = "linux");

/// What the system calls a window, for the functions here.
pub fn handle(window: &impl HasWindowHandle) -> Option<isize> {
    #[allow(clippy::cast_possible_wrap)]
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        RawWindowHandle::Xlib(w) => isize::try_from(w.window).ok(),
        RawWindowHandle::Wayland(w) => Some(w.surface.as_ptr() as isize),
        RawWindowHandle::AppKit(w) => Some(w.ns_view.as_ptr() as isize),
        _ => None,
    }
}

/// What the keyboard does while it is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// By its place: scan code set 1, `extended` with E0. Pause, which has no
    /// such code, is Num Lock's with E0.
    Key {
        code: u16,
        extended: bool,
        down: bool,
    },
    /// The window was left with keys held: they are to be let go of.
    Left,
    /// Ctrl+Alt+Shift+Q: the keyboard is this computer's again.
    Freed,
}

/// Which keys are held, and what becomes of each press.
#[derive(Debug, Default)]
pub struct Held(std::collections::BTreeSet<(u16, bool)>);

/// Where the keys of the chord are.
const CTRL: u16 = 0x1d;
const ALT: u16 = 0x38;
const SHIFTS: [u16; 2] = [0x2a, 0x36];
/// Without a code of its own, the system says which key the letter is: this is
/// Windows' own name for it.
pub const Q: u32 = 0x51;

impl Held {
    /// A key went down or up while the window has the keyboard; `letter` is
    /// Windows' own name for it. What to tell; `None`: it is this computer's.
    pub fn key(&mut self, code: u16, extended: bool, down: bool, letter: u32) -> Option<Pressed> {
        if !down {
            // Pressed before the window was entered: not ours.
            return self.0.remove(&(code, extended)).then_some(Pressed::Key {
                code,
                extended,
                down,
            });
        }
        let has = |code: u16| self.0.iter().any(|(held, _)| *held == code);
        if letter == Q && has(CTRL) && has(ALT) && SHIFTS.iter().any(|s| has(*s)) {
            self.0.clear();
            return Some(Pressed::Freed);
        }
        self.0.insert((code, extended));
        Some(Pressed::Key {
            code,
            extended,
            down,
        })
    }

    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// Whether there was anything to let go of.
    pub fn leave(&mut self) -> bool {
        let any = self.any();
        self.0.clear();
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_pressed_here_is_let_go_of_there() {
        let mut held = Held::default();
        // Alt+Tab brought somebody here: letting go of Alt is not for the
        // device.
        assert_eq!(held.key(ALT, false, false, 0), None);
        let key = |code, down| {
            Some(Pressed::Key {
                code,
                extended: false,
                down,
            })
        };
        assert_eq!(held.key(0x1e, false, true, 0x41), key(0x1e, true));
        // Held down, it repeats.
        assert_eq!(held.key(0x1e, false, true, 0x41), key(0x1e, true));
        assert_eq!(held.key(0x1e, false, false, 0x41), key(0x1e, false));
        assert!(!held.leave());
        held.key(0x1e, false, true, 0x41);
        assert!(held.leave() && !held.any());
    }

    #[test]
    fn one_chord_gives_the_keyboard_back() {
        let mut held = Held::default();
        for (code, extended) in [(CTRL, true), (ALT, false), (SHIFTS[1], false)] {
            assert!(matches!(
                held.key(code, extended, true, 0),
                Some(Pressed::Key { .. })
            ));
        }
        // Wherever Q is on this keyboard.
        assert_eq!(held.key(0x1e, false, true, Q), Some(Pressed::Freed));
        assert!(!held.any());
        assert_eq!(
            held.key(0x10, false, true, Q),
            Some(Pressed::Key {
                code: 0x10,
                extended: false,
                down: true
            })
        );
    }
}
