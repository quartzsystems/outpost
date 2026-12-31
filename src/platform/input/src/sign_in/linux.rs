// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Linux desktop asks for. Desktops have no common names for the parts
//! of their login and lock screens, but the login manager knows when one of
//! them is there, and both ask for the password of an account that was chosen.

use std::env;

use super::{Field, Prompt, Prompts};
use crate::Error;

pub struct Screen;

fn asks() -> Prompt {
    let get = |name: &str| env::var(name).unwrap_or_default();
    let is_asked =
        get("XDG_SESSION_CLASS") == "greeter" || service::logins::is_locked(&get("XDG_SESSION_ID"));
    if is_asked {
        Prompt::Asks {
            name: false,
            at_sign_in: false,
        }
    } else {
        Prompt::Unknown
    }
}

impl Prompts for Screen {
    fn look(&mut self) -> Result<Prompt, Error> {
        Ok(asks())
    }

    /// Such a screen has the keyboard to itself.
    fn focus(&mut self, _field: Field) -> Result<(), Error> {
        Ok(())
    }

    fn name(&mut self) -> Result<Option<String>, Error> {
        Ok(None)
    }
}
