// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The mouse and the keyboard of an X server, through its extension for tests,
//! which is how it offers that.

use x11rb::{
    connection::Connection,
    errors::ReplyError,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, ScreenSaver, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{codes::key_code, guard::Guard, keyboard::Spare};
use crate::{Act, Button, Error, Input};

/// X numbers keys as Linux does, from here on.
const FIRST: u16 = 8;
/// The left Shift, as X has it.
const SHIFT: u8 = 50;
/// One notch of a wheel.
const NOTCH: i32 = 120;

struct Server {
    connection: RustConnection,
    root: Window,
    spare: Option<Spare>,
}

/// The display that `DISPLAY` names, from the first thing that is done there.
#[derive(Default)]
pub struct X11 {
    server: Option<Server>,
    /// Goes with the block.
    guard: Option<Guard>,
    /// What does not make a whole notch yet, down the page and across.
    turned: [i32; 2],
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error(format!("the display did not take it: {e}"))
}

/// X's number for a button: it counts a wheel's notches as presses.
fn button(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

/// Which buttons a wheel presses, and how often, once so much has been turned.
fn notches(turned: &mut [i32; 2], vertical: i32, horizontal: i32) -> [(u8, i32); 2] {
    let mut whole = |i: usize, by: i32, more: u8, less: u8| {
        // Back again at once, without what is left from the other way.
        if by.signum() * turned[i].signum() < 0 {
            turned[i] = 0;
        }
        turned[i] += by;
        let count = turned[i] / NOTCH;
        turned[i] %= NOTCH;
        (if count > 0 { more } else { less }, count.abs())
    };
    [whole(0, vertical, 4, 5), whole(1, horizontal, 7, 6)]
}

impl Server {
    fn open() -> Result<Self, Error> {
        let (connection, screen) = x11rb::connect(None).map_err(failed)?;
        let root = connection.setup().roots[screen].root;
        let version = connection.xtest_get_version(2, 2).map_err(failed)?;
        version.reply().map_err(failed)?;
        Ok(Self {
            connection,
            root,
            spare: None,
        })
    }

    fn fake(&self, what: u8, detail: u8, x: i16, y: i16) -> Result<(), ReplyError> {
        // A motion's detail says whether it is from where the pointer is.
        self.connection
            .xtest_fake_input(what, detail, 0, self.root, x, y, 0)?;
        Ok(())
    }

    fn key(&self, code: u8, down: bool) -> Result<(), ReplyError> {
        let what = if down {
            KEY_PRESS_EVENT
        } else {
            KEY_RELEASE_EVENT
        };
        self.fake(what, code, 0, 0)
    }

    fn button(&self, button: u8, down: bool) -> Result<(), ReplyError> {
        let what = if down {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.fake(what, button, 0, 0)
    }

    fn act(&mut self, act: Act, turned: &mut [i32; 2]) -> Result<(), ReplyError> {
        match act {
            Act::Move { x, y } => {
                let near = |v: i32| i16::try_from(v.max(0)).unwrap_or(i16::MAX);
                self.fake(MOTION_NOTIFY_EVENT, 0, near(x), near(y))?;
            }
            Act::Button { button: b, down } => self.button(button(b), down)?,
            Act::Wheel {
                vertical,
                horizontal,
            } => {
                for (button, count) in notches(turned, vertical, horizontal) {
                    for _ in 0..count {
                        self.button(button, true)?;
                        self.button(button, false)?;
                    }
                }
            }
            Act::Key {
                code,
                extended,
                down,
            } => {
                let known = key_code(code, extended).and_then(|c| u8::try_from(c + FIRST).ok());
                if let Some(code) = known {
                    self.key(code, down)?;
                }
            }
            Act::Stir => {
                self.fake(MOTION_NOTIFY_EVENT, 1, 0, 0)?;
                self.connection.force_screen_saver(ScreenSaver::RESET)?;
            }
            Act::Type(c) => {
                let (server, root) = (&self.connection, self.root);
                let spare = match &mut self.spare {
                    Some(spare) => spare,
                    none => none.insert(Spare::new(server, root)?),
                };
                let Some(key) = spare.key(server, root, c)? else {
                    return Ok(());
                };
                if key.shift {
                    self.key(SHIFT, true)?;
                }
                self.key(key.code, true)?;
                self.key(key.code, false)?;
                if key.shift {
                    self.key(SHIFT, false)?;
                }
            }
        }
        self.connection.flush()?;
        // What went wrong before is said, and what is asked is done.
        x11rb::wrapper::ConnectionExt::sync(&self.connection)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(spare) = &mut self.spare {
            let _ = spare.end(&self.connection, self.root);
        }
    }
}

impl Input for X11 {
    fn act(&mut self, act: Act) -> Result<(), Error> {
        let server = match &mut self.server {
            Some(server) => server,
            none => none.insert(Server::open()?),
        };
        let done = server.act(act, &mut self.turned);
        if done.is_err() {
            // The next time from the beginning: it may be another server.
            self.server = None;
        }
        done.map_err(failed)
    }

    fn block(&mut self, on: bool) -> Result<(), Error> {
        if on == self.guard.is_some() {
            return Ok(());
        }
        self.guard = if on { Some(Guard::new()?) } else { None };
        Ok(())
    }

    fn is_blocked(&mut self) -> bool {
        if self.guard.as_ref().is_some_and(Guard::is_lifted) {
            self.guard = None;
        }
        self.guard.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_that_turns_slowly_makes_whole_notches() {
        let mut turned = [0; 2];
        assert_eq!(notches(&mut turned, 240, 0), [(4, 2), (6, 0)]);
        assert_eq!(notches(&mut turned, -120, 120), [(5, 1), (7, 1)]);
        let slowly: i32 = (0..8).map(|_| notches(&mut turned, 30, 0)[0].1).sum();
        assert_eq!(slowly, 2);
        assert_eq!(notches(&mut turned, 90, 0)[0].1, 0);
        // The other way begins anew.
        assert_eq!(notches(&mut turned, -120, 0)[0], (5, 1));
        assert_eq!(turned, [0, 0]);
    }
}
