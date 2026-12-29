// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What was printed at the device and has come here, until somebody has dealt
//! with it.

use std::collections::BTreeSet;

use bytes::Bytes;
use session::blob::Blob;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    pub number: u32,
    pub name: String,
    pub pages: u32,
    pub pdf: Bytes,
    /// Windows' print dialog is open for it, or it is being printed.
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintWish {
    Print(u32),
    Save(u32),
    Discard(u32),
}

#[derive(Debug, Default)]
pub struct State {
    pub all: Vec<Print>,
    /// One comes again if the device does not know that it has arrived.
    seen: BTreeSet<u32>,
}

impl State {
    /// Whether this one is new.
    pub fn came(&mut self, blob: Blob) -> bool {
        if !self.seen.insert(blob.number) {
            return false;
        }
        let name = blob.name.trim();
        self.all.push(Print {
            number: blob.number,
            name: if name.is_empty() { "Untitled" } else { name }.into(),
            pages: blob.pages,
            pdf: blob.data,
            busy: false,
        });
        true
    }

    pub fn find(&mut self, number: u32) -> Option<&mut Print> {
        self.all.iter_mut().find(|p| p.number == number)
    }

    pub fn discard(&mut self, number: u32) {
        self.all.retain(|p| p.number != number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_there_once_until_it_is_discarded() {
        let blob = |number, name: &str| Blob {
            number,
            name: name.into(),
            ..Blob::default()
        };
        let mut state = State::default();
        assert!(state.came(blob(5, "A letter")));
        assert!(state.came(blob(6, " ")));
        assert!(!state.came(blob(5, "A letter")));
        assert_eq!(state.all[1].name, "Untitled");
        state.discard(5);
        assert!(!state.came(blob(5, "A letter")));
        assert_eq!(state.all.len(), 1);
        assert!(state.find(5).is_none() && state.find(6).is_some());
    }
}
