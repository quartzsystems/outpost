// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard: what is copied from now on, and putting text there. Also
//! one that belongs to nobody.

#[cfg(windows)]
mod windows;

use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(windows)]
pub use windows::{open, text};

/// More than this is not passed on, in bytes.
pub const MOST: usize = 1 << 20;

/// What a clipboard has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Copied {
    /// Somebody copied this.
    Text(String),
    /// Or more than [`MOST`].
    TooLarge,
    /// What was to be put there is not, for this reason.
    Failed(String),
}

pub type Hear = Box<dyn Fn(Copied) + Send>;

/// Listens for as long as it is there. What was on it before is never said,
/// nor what a password manager marked as not to be kept, nor what was put
/// there through this.
pub trait Clipboard: Send {
    fn put(&self, text: String);
}

/// A clipboard for tests, whose clones are the same one.
#[derive(Clone, Default)]
pub struct Pretend(Arc<Mutex<Inside>>);

#[derive(Default)]
struct Inside {
    text: String,
    hear: Option<Hear>,
}

impl Pretend {
    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn text(&self) -> String {
        self.inside().text.clone()
    }

    /// Whether anybody listens.
    pub fn is_heard(&self) -> bool {
        self.inside().hear.is_some()
    }

    /// Somebody copies this.
    pub fn copy(&self, text: &str) {
        let mut inside = self.inside();
        text.clone_into(&mut inside.text);
        if let Some(hear) = &inside.hear {
            hear(if text.len() > MOST {
                Copied::TooLarge
            } else {
                Copied::Text(text.to_owned())
            });
        }
    }

    pub fn open(&self, hear: Hear) -> Box<dyn Clipboard> {
        self.inside().hear = Some(hear);
        Box::new(Listening(self.clone()))
    }
}

struct Listening(Pretend);

impl Clipboard for Listening {
    fn put(&self, text: String) {
        self.0.inside().text = text;
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.inside().hear = None;
    }
}
