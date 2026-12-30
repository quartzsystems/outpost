// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whose the keys are now: the device's, or this computer's, and then why.
//! All that decides it is here, and it is asked whenever anything has
//! happened, so that nothing can be forgotten that would give them back.

use std::collections::BTreeSet;

/// How things are, as far as they matter for typing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Typing {
    /// A question is open: about files that are there already, or one that is
    /// asked before something is done.
    pub question: bool,
    /// The browser for the device's folders is.
    pub folders: bool,
    /// Credentials are being typed here.
    pub form: bool,
    pub suspended: bool,
    /// Somebody gave the keyboard back to this computer.
    pub freed: bool,
}

/// Why keys stay here, although there is a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Question,
    Folders,
    Form,
    Suspended,
    Freed,
    /// Another window of this computer is in front.
    Elsewhere,
    /// Windows does not let the viewer have them.
    Deaf,
}

impl Typing {
    /// Why they stay here; `None`: they are the device's.
    pub fn why(self) -> Option<Why> {
        [
            (self.question, Why::Question),
            (self.folders, Why::Folders),
            (self.form, Why::Form),
            (self.suspended, Why::Suspended),
            (self.freed, Why::Freed),
        ]
        .into_iter()
        .find_map(|(is, why)| is.then_some(why))
    }
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Self::Question => "Typing is paused while a question is open.",
            Self::Folders => "Typing is paused while the folder window is open.",
            Self::Form => "Typing is paused while credentials are entered here.",
            Self::Suspended => "Your input is suspended. Essentials switches it on again.",
            Self::Freed | Self::Elsewhere => "Click the picture to type on the device.",
            Self::Deaf => "This computer does not let the viewer have its keyboard.",
        }
    }
}

/// More that were never confirmed than this are not waited for.
#[cfg_attr(not(windows), allow(dead_code))]
const WAITING: usize = 1000;

/// Counts keys, so that people can see on which side they stop.
#[derive(Debug, Default)]
pub struct Counted {
    pub sent: u64,
    /// The device's system has taken them.
    pub confirmed: u64,
    pub refused: u64,
    waiting: BTreeSet<u64>,
}

impl Counted {
    /// A key was sent, with this number among all input.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn sent(&mut self, number: u64) {
        self.sent += 1;
        self.waiting.insert(number);
        if self.waiting.len() > WAITING {
            self.waiting.pop_first();
        }
    }

    /// The device has dealt with this input; whether it was a key.
    pub fn done(&mut self, number: u64, refused: bool) -> bool {
        let was = self.waiting.remove(&number);
        if was {
            *(if refused {
                &mut self.refused
            } else {
                &mut self.confirmed
            }) += 1;
        }
        was
    }

    pub fn text(&self) -> String {
        let refused = match self.refused {
            0 => String::new(),
            n => format!(", {n} refused"),
        };
        format!(
            "{} sent, {} confirmed by the device{refused}",
            self.sent, self.confirmed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_the_devices_unless_there_is_a_reason() {
        let none = Typing::default();
        assert_eq!(none.why(), None);
        for (typing, why) in [
            (
                Typing {
                    question: true,
                    ..none
                },
                Why::Question,
            ),
            (
                Typing {
                    folders: true,
                    ..none
                },
                Why::Folders,
            ),
            (Typing { form: true, ..none }, Why::Form),
            (
                Typing {
                    suspended: true,
                    ..none
                },
                Why::Suspended,
            ),
            (
                Typing {
                    freed: true,
                    ..none
                },
                Why::Freed,
            ),
        ] {
            assert_eq!(typing.why(), Some(why));
        }
    }

    #[test]
    fn keys_are_counted_whatever_else_is_done_meanwhile() {
        let mut keys = Counted::default();
        keys.sent(1);
        keys.sent(3);
        keys.sent(4);
        // The mouse, which overtakes keys that wait for a text to be typed.
        assert!(!keys.done(5, false));
        assert!(keys.done(1, false) && keys.done(3, true) && !keys.done(3, false));
        assert_eq!((keys.sent, keys.confirmed, keys.refused), (3, 1, 1));
        assert_eq!(keys.text(), "3 sent, 1 confirmed by the device, 1 refused");
    }
}
