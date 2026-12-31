// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Mac asks for: the login window, the lock screen, and programs that
//! want a password.

use std::collections::VecDeque;

use super::{Field, Prompt, Prompts};
use crate::{
    Error,
    macos::{ax::Element, is_locked},
};

/// No window that asks for a password has more in it.
const MOST: usize = 400;

#[derive(Default)]
pub struct Screen {
    name: Option<Element>,
    password: Option<Element>,
}

impl Screen {
    /// Looks in the window that has the keyboard for a place that hides what is
    /// typed, and one before it that does not.
    fn find(&mut self) {
        (self.name, self.password) = (None, None);
        let system = Element::system();
        let Some(program) = system.element("AXFocusedApplication") else {
            return;
        };
        let Some(window) = program.element("AXFocusedWindow") else {
            return;
        };
        let mut left = VecDeque::from([window]);
        for _ in 0..MOST {
            let Some(at) = left.pop_front() else {
                return;
            };
            if at.text("AXSubrole").as_deref() == Some("AXSecureTextField") {
                self.password = Some(at);
                return;
            }
            let role = at.text("AXRole");
            if matches!(role.as_deref(), Some("AXTextField" | "AXComboBox")) {
                self.name = Some(at);
            } else {
                left.extend(at.parts());
            }
        }
    }
}

impl Prompts for Screen {
    fn look(&mut self) -> Result<Prompt, Error> {
        self.find();
        Ok(if self.password.is_some() {
            Prompt::Asks {
                name: self.name.is_some(),
                at_sign_in: false,
            }
        } else if is_locked() {
            // They need not say more than that.
            Prompt::Asks {
                name: false,
                at_sign_in: false,
            }
        } else {
            Prompt::Unknown
        })
    }

    fn focus(&mut self, field: Field) -> Result<(), Error> {
        let field = match field {
            Field::Name => &self.name,
            Field::Password => &self.password,
        };
        match field {
            Some(field) if field.focus() => Ok(()),
            Some(_) => Err(Error("the program does not take it there".into())),
            None if is_locked() => Ok(()),
            None => Err(Error("nothing asks for it any more".into())),
        }
    }

    fn name(&mut self) -> Result<Option<String>, Error> {
        let name = self.name.as_ref();
        name.map_or(Ok(None), |n| n.answered_text("AXValue"))
    }
}
