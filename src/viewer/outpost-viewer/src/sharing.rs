// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Share My Desktop: a monitor or a window of this computer, shown at the
//! device.

#[cfg(windows)]
use std::{
    thread,
    time::{Duration, Instant},
};

use capture::Offer;
#[cfg(windows)]
use capture::{Device, Shared, Source};

/// How often a viewer looks whether any of them shares.
#[cfg(windows)]
pub const LOOK_EVERY: Duration = Duration::from_millis(200);
/// All have their windows left out within this time.
#[cfg(windows)]
const ALL_LEFT_OUT: Duration = Duration::from_millis(500);

/// What can be shared, and what is.
#[derive(Debug, Default)]
pub struct State {
    pub offers: Vec<Offer>,
    /// What is shown at the device now.
    pub now: Option<Offer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareWish {
    /// What there is to share now.
    Look,
    Begin(Offer),
    End,
}

/// Something of this computer's own screen.
#[cfg(windows)]
pub struct Own {
    what: Shared,
    since: Instant,
    _sharing: window::Sharing,
}

#[cfg(windows)]
impl Own {
    pub fn new(what: Shared) -> Result<Self, String> {
        Ok(Self {
            what,
            _sharing: window::Sharing::begin().map_err(|e| e.0)?,
            since: Instant::now(),
        })
    }
}

#[cfg(windows)]
impl client::share::Screen for Own {
    fn open(&self) -> Result<Box<dyn Source>, capture::Error> {
        thread::sleep(ALL_LEFT_OUT.saturating_sub(self.since.elapsed()));
        capture::open_shared(self.what)
    }

    fn encoder(
        &self,
        settings: video::Settings,
        device: Option<&Device>,
        failed: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        video::encoder(settings, device, false, failed)
    }
}
