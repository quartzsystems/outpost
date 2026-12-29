// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where helpers run.

use std::{
    io::{self, Read, Write},
    sync::Arc,
    thread,
};

use crate::{helper, kit::Kit};

/// A running helper. It ends when `to` is dropped, and at the latest with the
/// `guard`.
pub struct Helper {
    pub to: Box<dyn Write + Send>,
    pub from: Box<dyn Read + Send>,
    pub guard: Box<dyn Send>,
}

pub trait Stage: Send + Sync {
    /// Who has the console. A helper started for somebody else is replaced.
    /// `None` while nobody has it, between two users.
    fn console(&self) -> Option<u32>;
    /// Starts a helper there. Its frames are numbered on from `sent`, of which
    /// `dropped` were given up.
    fn start(&self, sent: u64, dropped: u64) -> io::Result<Helper>;
    /// Ctrl+Alt+Del. An error is for the person at the viewer.
    fn secure_attention(&self) -> Result<(), String>;
}

/// Helpers as threads of this process, for tests.
pub struct InProcess(pub Arc<dyn Kit>);

impl Stage for InProcess {
    fn console(&self) -> Option<u32> {
        Some(1)
    }

    fn start(&self, sent: u64, dropped: u64) -> io::Result<Helper> {
        let (theirs, to) = io::pipe()?;
        let (from, output) = io::pipe()?;
        let kit = self.0.clone();
        thread::spawn(move || helper::run(kit, theirs, output, sent, dropped));
        Ok(Helper {
            to: Box::new(to),
            from: Box::new(from),
            guard: Box::new(()),
        })
    }

    fn secure_attention(&self) -> Result<(), String> {
        Err("there is nobody to call here".into())
    }
}

/// A system whose screen cannot be shown yet. The server offers no sessions
/// for it.
#[cfg(not(windows))]
pub struct NoScreen;

#[cfg(not(windows))]
impl Stage for NoScreen {
    fn console(&self) -> Option<u32> {
        None
    }

    fn start(&self, _sent: u64, _dropped: u64) -> io::Result<Helper> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn secure_attention(&self) -> Result<(), String> {
        Err("this system has none".into())
    }
}
