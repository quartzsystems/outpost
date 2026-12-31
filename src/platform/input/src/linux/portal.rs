// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The mouse and the keyboard of a Wayland desktop, through its portal, once
//! somebody has allowed it.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use portal::Desktop;

use super::{codes::key_code, keyboard::symbol_of, layout::characters, whole};
use crate::{Act, Button, Error};

/// Somebody may change the layout.
const KNOWN_FOR: Duration = Duration::from_secs(5);

/// Which screen a pixel of the desktop is on, by PipeWire's number, and where
/// there in the desktop's own units.
pub type Place<'a> = &'a dyn Fn(i32, i32) -> Option<(u32, f64, f64)>;

/// What acts there. The desktop lets go of what is held once nobody is
/// connected to it any more.
#[derive(Default)]
pub struct Through {
    turned: [i32; 2],
    /// What can be typed, as of then.
    known: Option<(Instant, Option<HashMap<char, u32>>)>,
}

/// Linux' number for a button.
fn button(button: Button) -> i32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

impl Through {
    pub fn act(&mut self, desktop: &Desktop, place: Place<'_>, act: Act) -> Result<(), Error> {
        let types = matches!(act, Act::Key { .. } | Act::Type(_));
        if !(if types {
            desktop.may_type
        } else {
            desktop.may_point
        }) {
            return Err(Error(
                "whoever allowed it at the device allowed looking only".into(),
            ));
        }
        if let Act::Type(c) = act
            && !c.is_control()
            && self.symbol(c).is_none()
        {
            // Not which one: it may be a password's.
            return Err(Error(
                "the device's keyboard layout has no key for some of the characters".into(),
            ));
        }
        self.done(desktop, place, act)
            .map_err(|e| Error(format!("the desktop did not take it: {e}")))
    }

    /// What the desktop calls a character. `None`: nobody can type it there.
    fn symbol(&mut self, c: char) -> Option<u32> {
        let symbol = symbol_of(c)?;
        if c.is_control() {
            return Some(symbol);
        }
        let is_new = |(at, _): &(Instant, _)| at.elapsed() < KNOWN_FOR;
        if !self.known.as_ref().is_some_and(is_new) {
            self.known = Some((Instant::now(), characters()));
        }
        match &self.known {
            Some((_, Some(known))) => known.get(&c).copied(),
            _ => Some(symbol),
        }
    }

    fn done(&mut self, desktop: &Desktop, place: Place<'_>, act: Act) -> Result<(), portal::Error> {
        match act {
            Act::Move { x, y } => match place(x, y) {
                Some((screen, x, y)) => desktop.point(screen, x, y),
                None => Ok(()),
            },
            Act::Button { button: b, down } => desktop.button(button(b), down),
            Act::Wheel {
                vertical,
                horizontal,
            } => {
                let up = whole(&mut self.turned[0], vertical);
                let right = whole(&mut self.turned[1], horizontal);
                if up != 0 {
                    desktop.wheel(false, -up)?;
                }
                if right != 0 {
                    desktop.wheel(true, right)?;
                }
                Ok(())
            }
            Act::Key {
                code,
                extended,
                down,
            } => match key_code(code, extended) {
                Some(code) => desktop.key(code.into(), down),
                None => Ok(()),
            },
            Act::Stir => {
                desktop.point_by(1.0, 0.0)?;
                desktop.point_by(-1.0, 0.0)
            }
            Act::Type(c) => {
                let Some(symbol) = self.symbol(c) else {
                    return Ok(());
                };
                desktop.symbol(symbol.cast_signed(), true)?;
                desktop.symbol(symbol.cast_signed(), false)
            }
        }
    }
}
