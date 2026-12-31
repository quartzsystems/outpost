// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeping whoever is in front of a Mac's displays from seeing them: all colors
//! are shown as black. What is captured is what is drawn, and stays as it is.
//! macOS gives every program's changes to that back when the program ends.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use objc2_core_graphics::{
    CGDisplayGammaTableCapacity, CGDisplayRestoreColorSyncSettings, CGError,
    CGGetDisplayTransferByFormula, CGSetDisplayTransferByFormula,
};

use super::places;
use crate::Error;

/// A display that comes, or wakes, has its colors again: it is looked after.
const AGAIN: Duration = Duration::from_millis(250);

fn failed(e: CGError) -> Error {
    Error::Failed(format!("the displays stay as they are: {e:?}"))
}

/// Whether all displays can be made dark.
pub fn can_cover() -> Result<(), Error> {
    let places = places()?;
    if places
        .iter()
        .all(|p| CGDisplayGammaTableCapacity(p.raw) > 0)
    {
        Ok(())
    } else {
        Err(Error::Failed(
            "A display of this Mac does not let its colors be changed.".into(),
        ))
    }
}

/// The brightest that a display shows, of 1.
pub fn brightest(raw: u32) -> Option<f32> {
    let mut v = [0.0f32; 9];
    let [a, b, c, d, e, f, g, h, i] = &mut v;
    // SAFETY: a place for each of the nine.
    let done = unsafe { CGGetDisplayTransferByFormula(raw, a, b, c, d, e, f, g, h, i) };
    (done == CGError::Success).then(|| v[1].max(v[4]).max(v[7]))
}

fn darken() -> Result<(), Error> {
    for place in places()? {
        if brightest(place.raw).is_some_and(|b| b <= 0.0) {
            continue;
        }
        let done =
            CGSetDisplayTransferByFormula(place.raw, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0);
        if done != CGError::Success {
            return Err(failed(done));
        }
    }
    Ok(())
}

/// All displays are dark for as long as this is there.
pub struct Cover {
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Cover {
    /// `lost` is told if it ends before.
    pub fn new(lost: impl FnOnce(String) + Send + 'static) -> Result<Self, Error> {
        can_cover()?;
        darken()?;
        let over = Arc::new(AtomicBool::new(false));
        let ends = over.clone();
        let thread = thread::spawn(move || {
            loop {
                thread::park_timeout(AGAIN);
                if ends.load(Ordering::Relaxed) {
                    return;
                }
                // For a moment there may be no display at all.
                if let Err(Error::Failed(e)) = darken() {
                    return lost(e);
                }
            }
        });
        Ok(Self {
            over,
            thread: Some(thread),
        })
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
        CGDisplayRestoreColorSyncSettings();
    }
}
