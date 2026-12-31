// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Share My Desktop: a monitor or a window of this computer, shown at the
//! device.

use std::{
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use capture::Offer;
use capture::{Device, Share, Shared, Source};

/// How often a viewer looks whether any of them shares.
pub const LOOK_EVERY: Duration = Duration::from_millis(200);
/// All have their windows left out within this time.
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
pub struct Own {
    what: Shared,
    /// Once it was opened.
    share: OnceLock<Share>,
    since: Instant,
    _sharing: window::Sharing,
}

impl Own {
    pub fn new(what: Shared) -> Result<Self, String> {
        Ok(Self {
            what,
            share: OnceLock::new(),
            _sharing: window::Sharing::begin().map_err(|e| e.0)?,
            since: Instant::now(),
        })
    }
}

impl client::share::Screen for Own {
    fn open(&self) -> Result<Box<dyn Source>, capture::Error> {
        thread::sleep(ALL_LEFT_OUT.saturating_sub(self.since.elapsed()));
        // The desktop may have to ask first, which is why this is not in `new`.
        if self.share.get().is_none() {
            let _ = self.share.set(Share::begin(self.what)?);
        }
        let none = || capture::Error::Failed("nothing is shared".into());
        self.share.get().ok_or_else(none)?.open()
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
