// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Mouse and keyboard, as if somebody were at the device.

pub mod below;
pub mod clipboard;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod sign_in;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::Through;
#[cfg(target_os = "macos")]
pub use macos::{adds, ask_to_act, can_block, is_locked, lock_screen, may_act, scan_code};

use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

/// What all input made here carries with it, so that it can be told from what
/// somebody does by hand, and from what other programs make.
pub const MARK: usize = 0x4f55_5450;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// To a pixel of the desktop, which has its zero where the primary display
    /// begins.
    Move {
        x: i32,
        y: i32,
    },
    Button {
        button: Button,
        down: bool,
    },
    /// In 120ths of a notch: up and to the right are more than 0.
    Wheel {
        vertical: i32,
        horizontal: i32,
    },
    /// By its place on the keyboard: scan code set 1, `extended` with E0.
    Key {
        code: u16,
        extended: bool,
        down: bool,
    },
    /// Nothing happens, but somebody was there.
    Stir,
    /// Types this character: with the keys that have it, or, where the
    /// keyboard's layout lacks it, by its Unicode value.
    Type(char),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// Why the device's own mouse and keyboard work again although nobody here ended
/// that.
pub const GIVEN_BACK: &str = if cfg!(windows) {
    "Somebody at the device pressed Ctrl+Alt+Del"
} else {
    "The device's desktop has given them back"
};

/// What takes input.
pub trait Input {
    fn act(&mut self, act: Act) -> Result<(), Error>;
    /// Has the device's own mouse and keyboard do nothing, or something again.
    /// Whoever blocks them can still act, from the same thread, and what ends
    /// with that thread is the block.
    fn block(&mut self, on: bool) -> Result<(), Error>;
    /// Whether they are blocked still: at the device, Ctrl+Alt+Del ends it.
    /// Asking changes nothing.
    fn is_blocked(&mut self) -> bool;
}

/// Knows what is held, so that nothing stays held when nobody is there to let
/// go of it.
pub struct Hands {
    input: Box<dyn Input + Send>,
    keys: BTreeSet<(u16, bool)>,
    buttons: BTreeSet<Button>,
    blocking: bool,
}

impl Hands {
    pub fn new(input: Box<dyn Input + Send>) -> Self {
        Self {
            input,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            blocking: false,
        }
    }

    pub fn block(&mut self, on: bool) -> Result<(), Error> {
        self.input.block(on)?;
        self.blocking = on;
        Ok(())
    }

    pub fn is_blocking(&self) -> bool {
        self.blocking
    }

    /// Whether the block was ended by somebody else since this was asked last.
    pub fn was_unblocked(&mut self) -> bool {
        let ended = self.blocking && !self.input.is_blocked();
        self.blocking &= !ended;
        ended
    }

    pub fn act(&mut self, act: Act) -> Result<(), Error> {
        match act {
            Act::Key {
                code,
                extended,
                down,
            } => {
                if down {
                    self.keys.insert((code, extended));
                } else {
                    self.keys.remove(&(code, extended));
                }
            }
            Act::Button { button, down } => {
                if down {
                    self.buttons.insert(button);
                } else {
                    self.buttons.remove(&button);
                }
            }
            Act::Move { .. } | Act::Wheel { .. } | Act::Stir | Act::Type(_) => {}
        }
        self.input.act(act)
    }

    /// Lets go of everything.
    pub fn release(&mut self) {
        let down = false;
        let buttons = std::mem::take(&mut self.buttons).into_iter();
        let keys = std::mem::take(&mut self.keys).into_iter();
        let acts = buttons
            .map(|button| Act::Button { button, down })
            .chain(keys.map(|(code, extended)| Act::Key {
                code,
                extended,
                down,
            }));
        for act in acts {
            // The next is let go of all the same.
            let _ = self.input.act(act);
        }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.release();
        if self.blocking {
            let _ = self.input.block(false);
        }
    }
}

/// Writes down what it is told, for tests.
#[derive(Debug, Clone, Default)]
pub struct Recorder {
    acts: Arc<Mutex<Vec<Act>>>,
    blocked: Arc<AtomicBool>,
}

impl Recorder {
    pub fn acts(&self) -> MutexGuard<'_, Vec<Act>> {
        self.acts.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked.load(Ordering::Relaxed)
    }

    /// Somebody presses Ctrl+Alt+Del at the device.
    pub fn unblock(&self) {
        self.blocked.store(false, Ordering::Relaxed);
    }
}

impl Input for Recorder {
    fn act(&mut self, act: Act) -> Result<(), Error> {
        self.acts().push(act);
        Ok(())
    }

    fn block(&mut self, on: bool) -> Result<(), Error> {
        self.blocked.store(on, Ordering::Relaxed);
        Ok(())
    }

    fn is_blocked(&mut self) -> bool {
        Self::is_blocked(self)
    }
}

/// This session's mouse and keyboard.
pub fn open() -> Box<dyn Input + Send> {
    #[cfg(windows)]
    return Box::new(windows::Session::with(MARK));
    #[cfg(target_os = "linux")]
    return Box::new(linux::X11::new());
    #[cfg(target_os = "macos")]
    Box::new(macos::Mac::with(MARK))
}

/// Whether [`Input::block`] can do anything here; if not, why.
#[cfg(target_os = "linux")]
pub fn can_block() -> Result<(), Error> {
    linux::can_block()
}

/// The same, but nobody can tell it from a person's: for tests that use a
/// program as people do.
pub fn by_hand() -> Box<dyn Input + Send> {
    #[cfg(windows)]
    return Box::new(windows::Session::with(0));
    #[cfg(target_os = "linux")]
    return Box::new(linux::X11::default());
    #[cfg(target_os = "macos")]
    Box::new(macos::Mac::with(0))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn nothing_stays_held() {
        let recorder = Recorder::default();
        let mut hands = Hands::new(Box::new(recorder.clone()));
        let key = |code, down| Act::Key {
            code,
            extended: false,
            down,
        };
        let left = |down| Act::Button {
            button: Button::Left,
            down,
        };
        for act in [key(29, true), key(46, true), key(46, false), left(true)] {
            hands.act(act).unwrap();
        }
        recorder.acts().clear();
        hands.block(true).unwrap();
        assert!(recorder.is_blocked() && !hands.was_unblocked());
        drop(hands);
        assert_eq!(*recorder.acts(), [left(false), key(29, false)]);
        assert!(!recorder.is_blocked());
        // Somebody at the device ends it, which is noticed once.
        let mut hands = Hands::new(Box::new(recorder.clone()));
        hands.block(true).unwrap();
        recorder.unblock();
        assert!(hands.was_unblocked() && !hands.was_unblocked() && !hands.is_blocking());
    }
}
