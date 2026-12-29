// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Mouse and keyboard, as if somebody were at the device.

#[cfg(windows)]
mod windows;

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
};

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
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// What takes input.
pub trait Input {
    fn act(&mut self, act: Act) -> Result<(), Error>;
}

/// Knows what is held, so that nothing stays held when nobody is there to let
/// go of it.
pub struct Hands {
    input: Box<dyn Input + Send>,
    keys: BTreeSet<(u16, bool)>,
    buttons: BTreeSet<Button>,
}

impl Hands {
    pub fn new(input: Box<dyn Input + Send>) -> Self {
        Self {
            input,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        }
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
            Act::Move { .. } | Act::Wheel { .. } => {}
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
    }
}

/// Writes down what it is told, for tests.
#[derive(Debug, Clone, Default)]
pub struct Recorder(Arc<Mutex<Vec<Act>>>);

impl Recorder {
    pub fn acts(&self) -> MutexGuard<'_, Vec<Act>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Input for Recorder {
    fn act(&mut self, act: Act) -> Result<(), Error> {
        self.acts().push(act);
        Ok(())
    }
}

/// This session's mouse and keyboard.
pub fn open() -> Box<dyn Input + Send> {
    #[cfg(windows)]
    return Box::new(windows::Session);
    #[cfg(not(windows))]
    Box::new(Recorder::default())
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
        drop(hands);
        assert_eq!(*recorder.acts(), [left(false), key(29, false)]);
    }
}
